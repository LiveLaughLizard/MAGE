//! The visualizer's scenes. The one built in is the mage's tower; more are files in
//! `~/.config/mage/scenes/<name>.toml`, made by `/visualizer new` (or the Generate
//! button in Settings → Visualizer), by hand, or by asking the model for one. Each is
//! listed in Settings → Visualizer to switch to.
//!
//! A scene says what stands where: the landmark the orb floats over, the moon, how many
//! stars and trees, how the hills roll. Its colours are names from the theme (`primary`,
//! `warning`…), never fixed colours, so every scene follows the theme in use.
//!
//! ```toml
//! seed = 7              # where the stars, trees and wisps fall
//! landmark = "henge"    # tower, spire, henge, tree or none
//! landmark_at = 0.3     # how far across, 0 (left) to 1 (right)
//! moon = "full"         # crescent, full or none
//! moon_at = 0.8
//! stars = 60
//! trees = 6
//! hills = 0.8           # how tall the far ridge is, 0 to 1
//! ripples = 1.5         # how often the hills rise and fall
//!
//! [colors]              # each a colour of the theme, by name
//! orb = "secondary"
//! aurora = "warning"
//! ```

use super::theme;
use gpui::Hsla;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The built-in scene's name.
pub(super) const BUILT_IN: &str = "tower";

/// What the orb floats over.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Landmark {
    /// A tower with a pointed roof and lit windows.
    #[default]
    Tower,
    /// A taller, thinner tower.
    Spire,
    /// Standing stones.
    Henge,
    /// A great tree.
    Tree,
    /// Nothing: the orb floats over the ground.
    None,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Moon {
    #[default]
    Crescent,
    Full,
    None,
}

/// The theme colour each part takes, by name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Colors {
    /// Tints the sky toward the horizon.
    pub sky: String,
    /// Tints the hills and the ground.
    pub land: String,
    /// The landmark, the cauldron's pot and the trees.
    pub landmark: String,
    pub stars: String,
    pub moon: String,
    /// The landmark's lit windows.
    pub windows: String,
    pub orb: String,
    pub cauldron: String,
    /// The aurora shades between these two.
    pub aurora: String,
    pub aurora_glow: String,
    pub stream: String,
    pub wisps: String,
    pub comets: String,
}

impl Default for Colors {
    fn default() -> Self {
        let name = str::to_owned;
        Colors {
            sky: name("chip"),
            land: name("primary"),
            landmark: name("chip"),
            stars: name("text_soft"),
            moon: name("text_soft"),
            windows: name("warning"),
            orb: name("primary"),
            cauldron: name("error"),
            aurora: name("success"),
            aurora_glow: name("secondary"),
            stream: name("secondary"),
            wisps: name("warning"),
            comets: name("text"),
        }
    }
}

impl Colors {
    fn all(&self) -> [(&'static str, &str); 13] {
        [
            ("sky", &self.sky),
            ("land", &self.land),
            ("landmark", &self.landmark),
            ("stars", &self.stars),
            ("moon", &self.moon),
            ("windows", &self.windows),
            ("orb", &self.orb),
            ("cauldron", &self.cauldron),
            ("aurora", &self.aurora),
            ("aurora_glow", &self.aurora_glow),
            ("stream", &self.stream),
            ("wisps", &self.wisps),
            ("comets", &self.comets),
        ]
    }
}

/// The colour called `name` in the theme in use (the text colour for a name that isn't
/// one, which loading a scene rules out).
pub(super) fn themed(name: &str) -> Hsla {
    theme::color_named(name).unwrap_or_else(theme::text)
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Scene {
    /// Where the stars, trees and wisps fall: any number, each a different scatter.
    pub seed: u32,
    pub landmark: Landmark,
    /// How far across the landmark stands, 0 (left) to 1 (right).
    pub landmark_at: f64,
    pub moon: Moon,
    pub moon_at: f64,
    pub stars: u32,
    pub trees: u32,
    /// How tall the far ridge is, 0 (flat) to 1.
    pub hills: f64,
    /// How often the hills rise and fall; 1 is gentle.
    pub ripples: f64,
    pub colors: Colors,
}

impl Default for Scene {
    fn default() -> Self {
        Scene {
            seed: 0,
            landmark: Landmark::Tower,
            landmark_at: 0.16,
            moon: Moon::Crescent,
            moon_at: 0.9,
            stars: 44,
            trees: 10,
            hills: 0.5,
            ripples: 1.,
            colors: Colors::default(),
        }
    }
}

impl Scene {
    /// A scene file's text as a scene, its numbers kept within what can be drawn.
    pub(super) fn parse(text: &str) -> anyhow::Result<Scene> {
        let mut scene: Scene = toml::from_str(text)?;
        for (part, name) in scene.colors.all() {
            if theme::color_named(name).is_none() {
                anyhow::bail!(
                    "colors.{part}: no theme colour called {name:?}; the colours are: {}",
                    theme::COLOR_NAMES.join(", ")
                );
            }
        }
        scene.landmark_at = scene.landmark_at.clamp(0.04, 0.96);
        scene.moon_at = scene.moon_at.clamp(0.04, 0.96);
        scene.stars = scene.stars.min(120);
        scene.trees = scene.trees.min(40);
        scene.hills = scene.hills.clamp(0., 1.);
        scene.ripples = scene.ripples.clamp(0.2, 4.);
        Ok(scene)
    }

    /// The scene called `name`: the built-in one, or the user's file.
    pub(super) fn load(name: &str) -> anyhow::Result<Scene> {
        if name == BUILT_IN {
            return Ok(Scene::default());
        }
        let path = file(name).ok_or_else(|| anyhow::anyhow!("no config directory"))?;
        let text = std::fs::read_to_string(&path)
            .map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))?;
        Scene::parse(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
    }

    /// A scene made from `dice` (any number): a landmark somewhere, a moon or none,
    /// hills of some height, and colours drawn from the theme's.
    pub(super) fn generate(dice: u64) -> Scene {
        // Each choice reads its own few bits, mixed so that close numbers differ.
        let roll = |n: u32| {
            f64::from(super::visualizer::scatter(
                dice as u32 ^ (dice >> 32) as u32,
                n,
            ))
        };
        let pick = |n: u32, from: &[&str]| from[(roll(n) * from.len() as f64) as usize].to_owned();
        let landmark = [
            Landmark::Tower,
            Landmark::Spire,
            Landmark::Henge,
            Landmark::Tree,
            Landmark::Spire,
            Landmark::Henge,
        ][(roll(1) * 6.) as usize];
        let landmark_at = 0.1 + 0.8 * roll(2);
        // The moon keeps to the other side of the sky from the landmark.
        let moon_at = if landmark_at < 0.5 {
            0.55 + 0.4 * roll(3)
        } else {
            0.06 + 0.4 * roll(3)
        };
        let round = |v: f64| (v * 100.).round() / 100.;
        const ACCENTS: &[&str] = &[
            "primary",
            "secondary",
            "success",
            "warning",
            "error",
            "md_strong",
        ];
        Scene {
            seed: 1 + (roll(4) * 9_999.) as u32,
            landmark,
            landmark_at: round(landmark_at),
            moon: [Moon::Crescent, Moon::Full, Moon::Crescent, Moon::None][(roll(5) * 4.) as usize],
            moon_at: round(moon_at),
            stars: 20 + (roll(6) * 70.) as u32,
            trees: (roll(7) * 22.) as u32,
            hills: round(0.15 + 0.85 * roll(8)),
            ripples: round(0.6 + 1.8 * roll(9)),
            colors: Colors {
                sky: pick(10, &["chip", "primary", "secondary", "selected_bg"]),
                land: pick(11, &["primary", "secondary", "chip", "muted"]),
                landmark: pick(12, &["chip", "selected_bg", "primary", "muted"]),
                stars: pick(13, &["text_soft", "text", "secondary"]),
                moon: pick(14, &["text_soft", "text", "md_strong"]),
                windows: pick(15, &["warning", "md_strong", "secondary"]),
                orb: pick(16, ACCENTS),
                cauldron: pick(17, ACCENTS),
                aurora: pick(18, ACCENTS),
                aurora_glow: pick(19, ACCENTS),
                stream: pick(20, &["secondary", "primary", "success", "md_code"]),
                wisps: pick(21, ACCENTS),
                comets: pick(22, &["text", "text_soft", "md_strong", "secondary"]),
            },
        }
    }

    /// A name for a generated scene, after its landmark: "ember-henge".
    pub(super) fn suggest_name(&self, dice: u64) -> String {
        const WORDS: &[&str] = &[
            "amber", "ember", "frost", "hollow", "moonlit", "quiet", "silver", "star", "storm",
            "violet", "wander", "winter",
        ];
        let place = match self.landmark {
            Landmark::Tower => "tower",
            Landmark::Spire => "spire",
            Landmark::Henge => "henge",
            Landmark::Tree => "grove",
            Landmark::None => "vale",
        };
        format!("{}-{place}", WORDS[(dice % WORDS.len() as u64) as usize])
    }

    /// The scene as a file, with a line on what it is.
    pub(super) fn to_file(&self) -> anyhow::Result<String> {
        Ok(format!(
            "# A scene for mage's visualizer. Change anything and run /reload to see it.\n\
             # landmark: tower, spire, henge, tree or none. moon: crescent, full or none.\n\
             # Places run from 0 (left) to 1 (right); hills from 0 (flat) to 1.\n\
             # Colours are names from the theme, so the scene follows it:\n\
             # {}.\n\n{}",
            theme::COLOR_NAMES.join(", "),
            toml::to_string(self)?
        ))
    }
}

fn dir() -> Option<PathBuf> {
    crate::config::global_dir().map(|d| d.join("scenes"))
}

fn file(name: &str) -> Option<PathBuf> {
    dir().map(|d| d.join(format!("{name}.toml")))
}

/// Whether `name` can be a scene's file name: letters, digits, `-` and `_`.
pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 40
        && name != BUILT_IN
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The user's scenes, by name.
pub(super) fn user_scenes() -> Vec<String> {
    let mut names: Vec<String> = dir()
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            if path.extension()? != "toml" {
                return None;
            }
            Some(path.file_stem()?.to_string_lossy().into_owned())
        })
        .filter(|n| valid_name(n))
        .collect();
    names.sort();
    names
}

/// Deletes the user's scene `name` by moving its file into the `deleted` folder among
/// the scenes (as `name-2.toml` and so on when that name is taken there), so it can be
/// brought back. Returns where it went.
pub(super) fn delete(name: &str) -> anyhow::Result<PathBuf> {
    if !valid_name(name) {
        anyhow::bail!("there's no scene of yours called {name}");
    }
    let dir = dir().ok_or_else(|| anyhow::anyhow!("no config directory"))?;
    delete_in(&dir, name)
}

fn delete_in(dir: &std::path::Path, name: &str) -> anyhow::Result<PathBuf> {
    let from = dir.join(format!("{name}.toml"));
    if !from.is_file() {
        anyhow::bail!("there's no scene of yours called {name}");
    }
    let bin = dir.join("deleted");
    std::fs::create_dir_all(&bin)?;
    let to = (1..)
        .map(|n| {
            bin.join(if n == 1 {
                format!("{name}.toml")
            } else {
                format!("{name}-{n}.toml")
            })
        })
        .find(|candidate| !candidate.exists())
        .unwrap_or_else(|| bin.join(format!("{name}.toml")));
    std::fs::rename(&from, &to)?;
    Ok(to)
}

/// Writes `scene` as the file for `name` (or, when `name` is `None`, for a suggested
/// name not yet taken), and returns the name and the file. A scene that exists is
/// never overwritten.
pub(super) fn save_new(
    scene: &Scene,
    name: Option<&str>,
    dice: u64,
) -> anyhow::Result<(String, PathBuf)> {
    let dir = dir().ok_or_else(|| anyhow::anyhow!("no config directory"))?;
    std::fs::create_dir_all(&dir)?;
    let name = match name {
        Some(name) => {
            if !valid_name(name) {
                anyhow::bail!(
                    "a scene's name is letters, digits, - and _ (and not \"{BUILT_IN}\")"
                );
            }
            if dir.join(format!("{name}.toml")).exists() {
                anyhow::bail!("there's already a scene called {name}");
            }
            name.to_owned()
        }
        None => {
            let base = scene.suggest_name(dice);
            (1..)
                .map(|n| {
                    if n == 1 {
                        base.clone()
                    } else {
                        format!("{base}-{n}")
                    }
                })
                .find(|candidate| !dir.join(format!("{candidate}.toml")).exists())
                .unwrap_or(base)
        }
    };
    let path = dir.join(format!("{name}.toml"));
    std::fs::write(&path, scene.to_file()?)?;
    Ok((name, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_a_scene_moves_it_aside_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("mage-scenes-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ember-henge.toml"), "stars = 10\n").unwrap();
        let first = delete_in(&dir, "ember-henge").unwrap();
        assert_eq!(first, dir.join("deleted/ember-henge.toml"));
        assert!(!dir.join("ember-henge.toml").exists());
        // The same name again: the first one deleted is kept too.
        std::fs::write(dir.join("ember-henge.toml"), "stars = 20\n").unwrap();
        let second = delete_in(&dir, "ember-henge").unwrap();
        assert_eq!(second, dir.join("deleted/ember-henge-2.toml"));
        assert_eq!(std::fs::read_to_string(first).unwrap(), "stars = 10\n");
        // A scene that isn't there.
        assert!(delete_in(&dir, "ember-henge").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_scene_file_sets_what_it_names_and_keeps_the_rest() {
        let scene = Scene::parse(
            "landmark = \"henge\"\nmoon = \"full\"\nstars = 500\nlandmark_at = 3.0\n[colors]\norb = \"secondary\"\n",
        )
        .unwrap();
        assert_eq!((scene.landmark, scene.moon), (Landmark::Henge, Moon::Full));
        assert_eq!(scene.colors.orb, "secondary");
        assert_eq!(scene.colors.aurora, Colors::default().aurora);
        // Numbers are kept within what can be drawn.
        assert_eq!((scene.stars, scene.landmark_at), (120, 0.96));
        assert_eq!(Scene::parse("").unwrap(), Scene::default());
    }

    #[test]
    fn a_scene_file_with_a_mistake_says_what_is_wrong() {
        let error = Scene::parse("[colors]\norb = \"#ff0000\"\n")
            .err()
            .unwrap()
            .to_string();
        assert!(
            error.contains("colors.orb") && error.contains("primary"),
            "{error}"
        );
        assert!(Scene::parse("landmark = \"castle\"").is_err());
        assert!(Scene::parse("moons = 2").is_err());
    }

    #[test]
    fn generated_scenes_differ_and_read_back_as_written() {
        let scenes: Vec<Scene> = (0..40u64)
            .map(|n| Scene::generate(n.wrapping_mul(0x9E37_79B9_7F4A_7C15)))
            .collect();
        for scene in &scenes {
            let text = scene.to_file().unwrap();
            assert_eq!(&Scene::parse(&text).unwrap(), scene, "{text}");
            assert!(valid_name(&scene.suggest_name(7)));
        }
        let mut landmarks: Vec<String> =
            scenes.iter().map(|s| format!("{:?}", s.landmark)).collect();
        landmarks.sort();
        landmarks.dedup();
        assert!(landmarks.len() >= 3, "{landmarks:?}");
        assert_ne!(scenes[0], scenes[1]);
    }

    #[test]
    fn scene_names_are_plain_file_names() {
        assert!(valid_name("ember-henge_2"));
        for bad in ["", "tower", "../x", "a b", "x.toml"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
}
