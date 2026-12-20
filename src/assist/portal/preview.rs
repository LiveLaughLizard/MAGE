//! Display-only settings for the local monitor stream. Binding uses the original pixels.
use image::{Rgba, RgbaImage};
use std::time::Duration;

pub(super) struct Preview {
    pub(super) duration: Duration,
    affine: Option<Affine>,
}

impl Preview {
    pub(super) fn configured() -> Result<Self, String> {
        let setting = |name| match std::env::var(name) {
            Ok(value) => Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => Ok(None),
            Err(_) => Err(format!("{name} must be valid UTF-8.")),
        };
        Self::parse(
            setting("MAGE_ASSIST_STREAM_SECONDS")?.as_deref(),
            setting("MAGE_ASSIST_PREVIEW_AFFINE")?.as_deref(),
        )
    }

    fn parse(seconds: Option<&str>, affine: Option<&str>) -> Result<Self, String> {
        let seconds = seconds
            .unwrap_or("10")
            .parse::<u64>()
            .ok()
            .filter(|n| (1..=60).contains(n))
            .ok_or("MAGE_ASSIST_STREAM_SECONDS must be an integer from 1 to 60.")?;
        Ok(Self {
            duration: Duration::from_secs(seconds),
            affine: affine.map(Affine::parse).transpose()?,
        })
    }

    pub(super) fn review(&self) -> String {
        let seconds = self.duration.as_secs();
        let article = if matches!(seconds, 8 | 11 | 18) {
            "an"
        } else {
            "a"
        };
        format!(
            "Share one monitor for {article} {seconds}-second Wayland stream check? Hold the temporary \
             PipeWire connection and show live local previews. \
             No saving, uploading or input. Stop cancels."
        )
    }

    pub(super) fn result(&self, frame: &RgbaImage) -> String {
        let seconds = self.duration.as_secs();
        let suffix = if seconds == 1 { "" } else { "s" };
        format!(
            "Verified the portal video source for {seconds} second{suffix} and closed the session. \
             Local preview from a {}×{} frame. Input remains disabled.",
            frame.width(),
            frame.height()
        )
    }

    pub(super) fn render(&self, frame: RgbaImage) -> Result<RgbaImage, String> {
        match &self.affine {
            None => Ok(frame),
            Some(transform) => transform.render(&frame, super::super::check),
        }
    }
}

// Store the inverse linear map to sample each output pixel exactly once.
struct Affine {
    inverse: [f64; 4],
    offset: [f64; 2],
}

impl Affine {
    fn parse(text: &str) -> Result<Self, String> {
        const INVALID: &str = "MAGE_ASSIST_PREVIEW_AFFINE needs a,b,c,d,tx,ty. Linear and inverse \
            coefficients must be within ±16 and translations within ±16384 pixels.";
        let mut fields = text.split(',');
        let mut values = [0.0; 6];
        for value in &mut values {
            *value = fields
                .next()
                .ok_or(INVALID)?
                .trim()
                .parse::<f64>()
                .map_err(|_| INVALID)?;
        }
        let [a, b, c, d, tx, ty] = values;
        let det = a * d - b * c;
        let inverse = [d / det, -b / det, -c / det, a / det];
        if fields.next().is_some()
            || ![tx, ty].iter().all(|v| v.abs() <= 16384.0)
            || ![a, b, c, d].iter().chain(&inverse).all(|v| v.abs() <= 16.0)
        {
            return Err(INVALID.into());
        }
        Ok(Self {
            inverse,
            offset: [tx, ty],
        })
    }

    fn render(
        &self,
        frame: &RgbaImage,
        check: impl Fn() -> Result<(), String>,
    ) -> Result<RgbaImage, String> {
        let (width, height) = frame.dimensions();
        let [a, b, c, d] = self.inverse;
        let [tx, ty] = self.offset;
        // The origin is the top-left canvas edge. Keep the negotiated size bound
        // even for large scales, clipping overflow and filling uncovered pixels.
        let mut output = RgbaImage::new(width, height);
        for (y, row) in output.rows_mut().enumerate() {
            check()?;
            let v = y as f64 + 0.5 - ty;
            for (x, pixel) in row.enumerate() {
                let u = x as f64 + 0.5 - tx;
                let sx = a * u + c * v;
                let sy = b * u + d * v;
                *pixel =
                    if sx >= 0.0 && sy >= 0.0 && sx < f64::from(width) && sy < f64::from(height) {
                        *frame.get_pixel(sx as u32, sy as u32)
                    } else {
                        Rgba([0, 0, 0, 255])
                    };
            }
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duration_is_bounded_and_disclosed() {
        let default = Preview::parse(None, None).unwrap();
        assert_eq!(default.duration, Duration::from_secs(10));
        assert!(default.affine.is_none());
        for invalid in ["", "-1", "0", "61", "1.5"] {
            assert!(Preview::parse(Some(invalid), None).is_err());
        }
        for seconds in ["1", "60"] {
            let preview = Preview::parse(Some(seconds), None).unwrap();
            assert!(preview.review().contains(&format!("{seconds}-second")));
            assert!(
                preview
                    .result(&RgbaImage::new(1, 1))
                    .contains(&format!("for {seconds} second"))
            );
        }
    }

    #[test]
    fn reject_unbounded_or_singular_transforms() {
        for invalid in [
            "",
            "1,0,0,1,0",
            "1,0,0,1,0,0,1",
            "NaN,0,0,1,0,0",
            "1,0,0,1,inf,0",
            "1,0,0,1,0,-16385",
            "17,0,0,1,0,0",
            "1,2,2,4,0,0",
            "0.01,0,0,1,0,0",
        ] {
            assert!(Preview::parse(None, Some(invalid)).is_err(), "{invalid}");
        }
    }

    #[test]
    fn translated_shear_clips_and_can_be_stopped() {
        let input = RgbaImage::from_fn(3, 2, |x, y| Rgba([(x + 3 * y + 1) as u8, 0, 0, 255]));
        let affine = Affine::parse("1,0,1,1,-1,0").unwrap();
        let output = affine.render(&input, || Ok(())).unwrap();
        assert_eq!(output.dimensions(), input.dimensions());
        assert_eq!(
            output.pixels().map(|p| p[0]).collect::<Vec<_>>(),
            [2, 3, 0, 4, 5, 6]
        );
        assert_eq!(output.get_pixel(2, 0)[3], 255);
        assert!(affine.render(&input, || Err("Stopped.".into())).is_err());
    }
}
