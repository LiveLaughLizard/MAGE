use image::{RgbaImage, imageops};
use rav1e::prelude::{
    ColorDescription, ColorPrimaries, Config, EncoderConfig, Frame, FrameType, MatrixCoefficients,
    TransferCharacteristics,
};

pub(super) struct Encoder {
    config: Config,
    header: Vec<u8>,
    width: usize,
    height: usize,
}

impl Encoder {
    pub(super) fn new(width: usize, height: usize) -> Result<Self, String> {
        let mut settings = EncoderConfig::with_speed_preset(10);
        settings.width = width;
        settings.height = height;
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

    pub(super) fn header(&self) -> Vec<u8> {
        self.header.clone()
    }

    pub(super) fn frame(&mut self, image: &RgbaImage) -> Result<(Vec<u8>, bool), String> {
        // Even in low-latency mode rav1e needs a future frame unless flushed.
        // Flush a fresh video context per capture so every packet stands alone.
        let mut context = self
            .config
            .new_context::<u8>()
            .map_err(|e| format!("Cannot configure AV1: {e}"))?;
        let mut frame = context.new_frame();
        let size = (self.width as u32, self.height as u32);
        let resized;
        let image = if image.dimensions() == size {
            image
        } else {
            resized = imageops::resize(image, size.0, size.1, imageops::FilterType::Nearest);
            &resized
        };
        fill_planes(&mut frame, image);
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

fn fill_planes(frame: &mut Frame<u8>, image: &RgbaImage) {
    let [y, u, v] = &mut frame.planes;
    let (ys, us, vs) = (y.cfg.stride, u.cfg.stride, v.cfg.stride);
    let y = y.data_origin_mut();
    let u = u.data_origin_mut();
    let v = v.data_origin_mut();
    let width = image.width() as usize;
    let pixels = image.as_raw();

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
                    y[j * ys + i] = (16 + ((66 * r + 129 * g + 25 * b + 128) >> 8)) as u8;
                    cb += -38 * r - 74 * g + 112 * b;
                    cr += 112 * r - 94 * g - 18 * b;
                }
            }
            u[row / 2 * us + col / 2] = (128 + ((cb + 512) >> 10)) as u8;
            v[row / 2 * vs + col / 2] = (128 + ((cr + 512) >> 10)) as u8;
        }
    }
}
