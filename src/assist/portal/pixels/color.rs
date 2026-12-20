//! Convert explicit BT.2100 signals to opaque sRGB for the screenshot.
use super::{BT2020, FULL, LIMITED, Offer, Video, yuv};
use pipewire::spa::sys::{
    SPA_VIDEO_COLOR_MATRIX_RGB as RGB, SPA_VIDEO_COLOR_PRIMARIES_BT709 as REC709,
    SPA_VIDEO_COLOR_PRIMARIES_BT2020 as REC2020, SPA_VIDEO_TRANSFER_ARIB_STD_B67 as HLG,
    SPA_VIDEO_TRANSFER_BT601, SPA_VIDEO_TRANSFER_BT709, SPA_VIDEO_TRANSFER_SMPTE2084 as PQ,
    SPA_VIDEO_TRANSFER_SRGB,
};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Profile {
    Sdr,
    Pq,
    Hlg,
}

pub(in crate::assist::portal) fn color_supported(
    format: u32,
    range: Option<u32>,
    matrix: Option<u32>,
    transfer: Option<u32>,
    primaries: Option<u32>,
) -> bool {
    Profile::select(Video::from_raw(format), range, matrix, transfer, primaries).is_some()
}

impl Profile {
    pub(super) fn for_offer(offer: Offer) -> Option<Self> {
        Self::select(
            Video::from_raw(offer.format.0),
            offer.range,
            offer.matrix,
            offer.transfer,
            offer.primaries,
        )
    }

    fn select(
        pixel: Video,
        range: Option<u32>,
        matrix: Option<u32>,
        transfer: Option<u32>,
        primaries: Option<u32>,
    ) -> Option<Self> {
        if !yuv(pixel)
            && (!matches!(range, None | Some(FULL)) || !matches!(matrix, None | Some(RGB)))
        {
            return None;
        }
        match (transfer, primaries) {
            (
                None
                | Some(SPA_VIDEO_TRANSFER_SRGB | SPA_VIDEO_TRANSFER_BT709 | SPA_VIDEO_TRANSFER_BT601),
                None | Some(REC709),
            ) => Some(Self::Sdr),
            (Some(t @ (PQ | HLG)), Some(REC2020))
                if pixel != Video::GRAY8
                    && (!yuv(pixel)
                        || (matrix == Some(BT2020) && matches!(range, Some(FULL | LIMITED)))) =>
            {
                Some(if t == PQ { Self::Pq } else { Self::Hlg })
            }
            _ => None,
        }
    }

    pub(super) fn packed10(self, pixel: Video, bytes: &[u8]) -> Option<[u8; 4]> {
        let word = u32::from_le_bytes(bytes.try_into().ok()?);
        let (rgb, reversed) = match pixel {
            Video::xRGB_210LE | Video::ARGB_210LE => (word, false),
            Video::xBGR_210LE | Video::ABGR_210LE => (word, true),
            Video::RGBx_102LE | Video::RGBA_102LE => (word >> 2, false),
            Video::BGRx_102LE | Video::BGRA_102LE => (word >> 2, true),
            _ => return None,
        };
        let mut signal = [rgb >> 20, rgb >> 10, rgb].map(|v| (v & 1023) as f32 / 1023.);
        if reversed {
            signal.reverse();
        }
        Some(self.convert(signal))
    }

    pub(super) fn rgba(self, rgba: [u8; 4]) -> [u8; 4] {
        if self == Self::Sdr {
            return rgba;
        }
        let [r, g, b, _] = rgba;
        self.convert([r, g, b].map(|v| v as f32 / 255.))
    }

    fn convert(self, signal: [f32; 3]) -> [u8; 4] {
        let linear = match self {
            Self::Sdr => return quantize(signal),
            Self::Pq => signal.map(pq_nits),
            Self::Hlg => {
                // BT.2100 reference display: 1000 nits and system gamma 1.2.
                let scene = signal.map(hlg_scene);
                let gain = 1000. * luminance(scene).powf(0.2);
                scene.map(|v| v * gain)
            }
        };
        // Apply a luminance-based Reinhard shoulder in nits, then transform
        // linear BT.2020 to linear sRGB (both D65) before clipping the gamut.
        let scale = (50. + luminance(linear)).recip();
        let [r, g, b] = linear.map(|v| v * scale);
        quantize(
            [
                1.660491 * r - 0.587641 * g - 0.072850 * b,
                -0.124550 * r + 1.1329 * g - 0.008350 * b,
                -0.018151 * r - 0.100579 * g + 1.11873 * b,
            ]
            .map(srgb),
        )
    }
}

fn luminance([r, g, b]: [f32; 3]) -> f32 {
    0.2627 * r + 0.6780 * g + 0.0593 * b
}

fn pq_nits(signal: f32) -> f32 {
    let v = signal.powf(32. / 2523.);
    let ratio = (v - 3424. / 4096.).max(0.) / (2413. / 128. - 2392. / 128. * v);
    10000. * ratio.powf(16384. / 2610.)
}

fn hlg_scene(v: f32) -> f32 {
    if v <= 0.5 {
        v * v / 3.
    } else {
        (((v - 0.5599107) / 0.17883277).exp() + 0.28466892) / 12.
    }
}

fn srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    }
}

fn quantize(rgb: [f32; 3]) -> [u8; 4] {
    let [r, g, b] = rgb.map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
    [r, g, b, 255]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assist::portal::pixels::{
        BT709, Pod, decode_frame, matches_layout, request_layout, test_offer,
    };

    #[test]
    fn reference_levels_and_gamut() {
        assert!((pq_nits(0.5080784) - 100.).abs() < 0.02);
        assert!((pq_nits(0.7518271) - 1000.).abs() < 0.2);
        assert!((hlg_scene(0.75) - 0.265).abs() < 0.001);
        for profile in [Profile::Pq, Profile::Hlg] {
            assert_eq!(profile.convert([0.; 3]), [0, 0, 0, 255]);
            let [r, g, b, a] = profile.convert([0.75; 3]);
            assert_eq!([g, b, a], [r, r, 255]);
            assert!(r > 220 && r < profile.convert([1.; 3])[0]);
            // The Rec.2020 red component pushes the green below the sRGB gamut.
            assert_eq!(profile.convert([0.9, 0.3, 0.])[1], 0);
        }
    }

    #[test]
    fn packed_rgb10_respects_channel_order_and_padding() {
        for (pixel, shift) in [
            (Video::xRGB_210LE, 20),
            (Video::ARGB_210LE, 20),
            (Video::xBGR_210LE, 0),
            (Video::ABGR_210LE, 0),
            (Video::RGBx_102LE, 22),
            (Video::RGBA_102LE, 22),
            (Video::BGRx_102LE, 2),
            (Video::BGRA_102LE, 2),
        ] {
            let mut offer = test_offer((pixel.as_raw(), 1, 1), false);
            let word = (512_u32 << shift).to_le_bytes();
            let read = |o| decode_frame(o, 4, &word).unwrap()[(0, 0)].0;
            assert_eq!(read(offer), [128, 0, 0, 255]);
            offer.transfer = Some(PQ);
            offer.primaries = Some(REC2020);
            assert_eq!(read(offer), [255, 0, 0, 255]);
            assert!(decode_frame(offer, 4, &word[..3]).is_none());
        }
    }

    #[test]
    fn hdr_requires_explicit_matching_colorimetry() {
        for transfer in [PQ, HLG] {
            let mut offer = test_offer((Video::NV12.as_raw(), 2, 2), false);
            offer.transfer = Some(transfer);
            offer.range = Some(LIMITED);
            offer.matrix = Some(BT2020);
            assert!(request_layout(offer).is_err());
            offer.primaries = Some(REC2020);
            let bytes = request_layout(offer).unwrap();
            let param = Pod::from_bytes(&bytes);
            assert!(matches_layout(param, offer));
            let frame = decode_frame(offer, 2, &[16, 235, 16, 235, 128, 128]).unwrap();
            assert_eq!(frame[(0, 0)].0, [0, 0, 0, 255]);
            assert!(frame[(1, 0)].0[0] > 245);
            let other = if transfer == PQ { HLG } else { PQ };
            assert!(!matches_layout(
                param,
                Offer {
                    transfer: Some(other),
                    ..offer
                }
            ));
            for invalid in [
                Offer {
                    primaries: Some(REC709),
                    ..offer
                },
                Offer {
                    transfer: None,
                    ..offer
                },
                Offer {
                    transfer: Some(u32::MAX),
                    ..offer
                },
                Offer {
                    range: None,
                    ..offer
                },
                Offer {
                    matrix: Some(BT709),
                    ..offer
                },
            ] {
                assert!(request_layout(invalid).is_err());
                assert!(!matches_layout(param, invalid));
                assert!(decode_frame(invalid, 2, &[128; 6]).is_none());
            }
        }
    }
}
