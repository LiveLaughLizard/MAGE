//! Fixed and accessibility-based masks apply only to the planner's visual observation. Keep
//! the original pixels for local target comparison, never for masked transport.
use super::{frame::Rect, platform::Snapshot, targeting::Control};
use image::{Rgba, RgbaImage};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Masks {
    display: usize,
    origin: [i32; 2],
    size: [u32; 2],
    rectangles: Vec<[u32; 4]>,
}

const INVALID: &str = "Invalid planner masks. No image sent.";

pub(super) fn masked(s: &Snapshot, controls: &[Control]) -> Result<Option<RgbaImage>, String> {
    let fixed = match std::env::var("MAGE_ASSIST_MASKS") {
        Err(std::env::VarError::NotPresent) => None,
        Err(_) => return Err(INVALID.into()),
        Ok(value) => Some(apply(s, &value)?),
    };
    adaptive(s, controls, fixed).map_err(String::from)
}

fn adaptive(
    s: &Snapshot,
    controls: &[Control],
    mut image: Option<RgbaImage>,
) -> Result<Option<RgbaImage>, &'static str> {
    let bounds = Rect {
        x: s.origin.0,
        y: s.origin.1,
        width: s.image.width(),
        height: s.image.height(),
    };
    for c in controls.iter().filter(|c| c.visible) {
        // Secure controls must stop sharing, not merely disappear under a mask.
        if c.secure {
            return Err("Cannot share a screen containing sensitive controls.");
        }
        // Names can be missing, and even a disabled field can display private data.
        let field = matches!(
            c.role.as_str(),
            "entry" | "text" | "edit" | "AXTextField" | "AXTextArea"
        );
        if !field {
            let label = c.name.to_ascii_lowercase().replace([' ', '-', '_'], "");
            if ![
                "apikey",
                "accesskey",
                "token",
                "secret",
                "bearer",
                "email",
                "phone",
                "accountnumber",
            ]
            .iter()
            .any(|key| label.contains(key))
            {
                continue;
            }
        }
        let rect = c.rect.clip(bounds).ok_or(INVALID)?;
        let x = rect.x.abs_diff(bounds.x);
        let y = rect.y.abs_diff(bounds.y);
        blackout(
            image.get_or_insert_with(|| s.image.clone()),
            x,
            y,
            x + rect.width,
            y + rect.height,
        );
    }
    Ok(image)
}

fn blackout(image: &mut RgbaImage, x: u32, y: u32, right: u32, bottom: u32) {
    for row in y..bottom {
        for col in x..right {
            image.put_pixel(col, row, Rgba([0, 0, 0, 255]));
        }
    }
}

fn apply(s: &Snapshot, spec: &str) -> Result<RgbaImage, &'static str> {
    if spec.len() > 4096 {
        return Err(INVALID);
    }
    let masks: Masks = serde_json::from_str(spec).map_err(|_| INVALID)?;
    if masks.display != s.display
        || masks.origin != [s.origin.0, s.origin.1]
        || masks.size != [s.image.width(), s.image.height()]
    {
        return Err("Planner masks do not match the display geometry. No image sent.");
    }
    if !(1..=32).contains(&masks.rectangles.len()) {
        return Err(INVALID);
    }
    let mut image = s.image.clone();
    for [x, y, w, h] in masks.rectangles {
        let right = x.checked_add(w).ok_or(INVALID)?;
        let bottom = y.checked_add(h).ok_or(INVALID)?;
        if w == 0 || h == 0 || right > image.width() || bottom > image.height() {
            return Err(INVALID);
        }
        blackout(&mut image, x, y, right, bottom);
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field() -> Control {
        Control {
            id: 1,
            name: String::new(),
            role: "entry".into(),
            rect: Rect {
                x: -3,
                y: 1,
                width: 2,
                height: 1,
            },
            visible: true,
            secure: false,
            enabled: false,
            actionable: false,
            focused: false,
        }
    }

    #[test]
    fn fields_follow_desktop_coordinates_and_combine_with_fixed_masks() {
        let mut s = Snapshot::fixture();
        s.origin = (-2, 0);
        let fixed = apply(
            &s,
            r#"{"display":0,"origin":[-2,0],"size":[2,2],"rectangles":[[1,0,1,2]]}"#,
        )
        .unwrap();
        let masked = adaptive(&s, &[field()], Some(fixed)).unwrap().unwrap();
        let black = Rgba([0, 0, 0, 255]);
        assert_eq!(masked[(0, 1)], black);
        assert_ne!(s.image[(0, 1)], black);
        assert_eq!(masked[(1, 0)], black);
        assert_eq!(masked[(0, 0)], s.image[(0, 0)]);
    }

    #[test]
    fn detects_fields_and_private_labels_without_configuration() {
        let mut s = Snapshot::fixture();
        s.origin = (-2, 0);
        let mut c = field();
        let check = |c: &Control| adaptive(&s, std::slice::from_ref(c), None);
        for role in ["entry", "text", "edit", "AXTextField", "AXTextArea"] {
            c.role = role.into();
            assert!(check(&c).unwrap().is_some());
        }
        c.role = "label".into();
        c.name = "Next".into();
        assert!(check(&c).unwrap().is_none());
        c.name = "API_KEY: example".into();
        assert!(check(&c).unwrap().is_some());
        c.visible = false;
        assert!(check(&c).unwrap().is_none());
        c.visible = true;
        c.secure = true;
        assert!(check(&c).is_err());
    }

    #[test]
    fn masked_review_preserves_exact_local_target_and_rejects_layout_drift() {
        let mut s = Snapshot::fixture();
        s.origin = (-2, 0);
        let spec = r#"{"display":0,"origin":[-2,0],"size":[2,2],"rectangles":[[1,0,1,2]]}"#;
        let masked = apply(&s, spec).unwrap();
        assert_eq!(masked[(1, 1)], Rgba([0, 0, 0, 255]));
        assert_eq!(masked[(0, 1)], s.image[(0, 1)]);
        assert_ne!(masked[(1, 1)], s.image[(1, 1)]);
        for rect in ["", "[1,0,0,1]", "[1,0,2,1]", "[4294967295,0,2,1]"] {
            assert!(apply(&s, &spec.replace("[1,0,1,2]", rect)).is_err());
        }
        s.origin = (0, 0);
        assert!(apply(&s, spec).is_err());
    }
}
