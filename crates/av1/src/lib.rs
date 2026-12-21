use image::{RgbaImage, imageops};
use rav1e::prelude::{
    ColorDescription, ColorPrimaries, Config, EncoderConfig, FrameType, MatrixCoefficients,
    TransferCharacteristics,
};

pub struct Encoder {
    config: Config,
    header: Vec<u8>,
    width: usize,
    height: usize,
}

impl Encoder {
    pub fn new(width: usize, height: usize) -> Result<Self, String> {
        let mut settings = EncoderConfig::with_speed_preset(10);
        settings.width = width;
        settings.height = height;
        // Encode large frames in parallel without queuing more frames.
        if width.saturating_mul(height) >= 1280 * 720 {
            settings.tiles = std::thread::available_parallelism().map_or(1, |n| n.get().min(16));
        }
        settings.low_latency = true;
        settings.speed_settings.rdo_lookahead_frames = 1;
        settings.color_description = Some(ColorDescription {
            color_primaries: ColorPrimaries::BT709,
            transfer_characteristics: TransferCharacteristics::SRGB,
            matrix_coefficients: MatrixCoefficients::BT601,
        });
        let config = Config::default().with_encoder_config(settings);
        let header = config
            .new_context::<u8>()
            .map_err(|e| format!("Cannot configure AV1: {e}"))?
            .container_sequence_header();
        Ok(Self {
            config,
            header,
            width,
            height,
        })
    }

    pub fn header(&self) -> Vec<u8> {
        self.header.clone()
    }

    pub fn frame(&mut self, image: &Sample) -> Result<(Vec<u8>, bool), String> {
        if image.size != (self.width as u32, self.height as u32) {
            return Err("AV1 frame dimensions changed.".into());
        }
        // Even in low-latency mode rav1e needs a future frame unless flushed.
        // Flush a fresh video context per capture so every packet stands alone.
        let mut context = self
            .config
            .new_context::<u8>()
            .map_err(|e| format!("Cannot configure AV1: {e}"))?;
        let mut frame = context.new_frame();
        let [y, u, v] = &mut frame.planes;
        y.copy_from_raw_u8(&image.y, self.width, 1);
        u.copy_from_raw_u8(&image.u, self.width / 2, 1);
        v.copy_from_raw_u8(&image.v, self.width / 2, 1);
        context
            .send_frame(frame)
            .map_err(|e| format!("Cannot submit AV1 frame: {e}"))?;
        context.flush();
        let packet = context
            .receive_packet()
            .map_err(|e| format!("Cannot encode AV1 frame: {e}"))?;
        Ok((packet.data, packet.frame_type == FrameType::KEY))
    }
}

/// Keep only the unpadded 4:2:0 planes while waiting for sharing to end.
pub struct Sample {
    pub size: (u32, u32),
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

pub fn sample(image: &RgbaImage, size: (u32, u32)) -> Sample {
    let resized;
    let image = if image.dimensions() == size {
        image
    } else {
        // Average source pixels so thin strokes do not disappear between samples.
        resized = imageops::thumbnail(image, size.0, size.1);
        &resized
    };
    let width = image.width() as usize;
    let pixels = image.as_raw();
    let len = width * image.height() as usize;
    let mut y = vec![0; len];
    let mut u = vec![0; len / 4];
    let mut v = vec![0; len / 4];

    // Use limited-range BT.601 and average chroma over each 2 by 2 block.
    for row in (0..image.height() as usize).step_by(2) {
        for col in (0..width).step_by(2) {
            let (mut cb, mut cr) = (0, 0);
            for j in row..row + 2 {
                for i in col..col + 2 {
                    let p = (j * width + i) * 4;
                    let r = i32::from(pixels[p]);
                    let g = i32::from(pixels[p + 1]);
                    let b = i32::from(pixels[p + 2]);
                    y[j * width + i] = (16 + ((66 * r + 129 * g + 25 * b + 128) >> 8)) as u8;
                    cb += -38 * r - 74 * g + 112 * b;
                    cr += 112 * r - 94 * g - 18 * b;
                }
            }
            let index = row / 2 * (width / 2) + col / 2;
            u[index] = (128 + ((cb + 512) >> 10)) as u8;
            v[index] = (128 + ((cr + 512) >> 10)) as u8;
        }
    }
    Sample { size, y, u, v }
}
