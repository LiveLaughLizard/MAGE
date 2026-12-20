//! Intersect a Node's EnumFormat offers with bounded raw video.
//! A compatible offer is not a configured stream or proof of display identity.
use anyhow::{Context, Result, bail, ensure};
use pipewire::spa::sys::{
    SPA_FORMAT_VIDEO_colorMatrix as VIDEO_MATRIX,
    SPA_FORMAT_VIDEO_colorPrimaries as VIDEO_PRIMARIES, SPA_FORMAT_VIDEO_colorRange as VIDEO_RANGE,
    SPA_FORMAT_VIDEO_transferFunction as VIDEO_TRANSFER,
};

const ID: u32 = 3;
const RECTANGLE: u32 = 10;
const OBJECT: u32 = 15;
const CHOICE: u32 = 19;
const ENUM_FORMAT: u32 = 3;
const FORMAT: u32 = 0x40003;
const VIDEO_FORMAT: u32 = 0x20001;
const VIDEO_MODIFIER: u32 = 0x20002;
const VIDEO_SIZE: u32 = 0x20003;
pub(super) const MAX_OFFERS: u32 = 16;
pub(super) const QUERY: i32 = 5;

fn word(bytes: &[u8]) -> Result<u32> {
    Ok(u32::from_ne_bytes(
        bytes.get(..4).context("short word")?.try_into()?,
    ))
}

fn pod<'a>(bytes: &mut &'a [u8], kind: u32) -> Result<&'a [u8]> {
    let size = word(bytes)? as usize;
    ensure!(size <= 256 * 1024 && word(&bytes[4..])? == kind && size <= bytes.len() - 8);
    let body = &bytes[8..8 + size];
    *bytes = bytes
        .get(8 + size.next_multiple_of(8)..)
        .context("short pod")?;
    Ok(body)
}

#[derive(Default)]
pub(super) struct Negotiation {
    bound: bool,
    pub(super) identified: bool,
    next: u32,
    selected: Option<super::super::pixels::Offer>,
}

impl Negotiation {
    pub(super) fn bind(&mut self) -> Result<()> {
        ensure!(!self.bound);
        self.bound = true;
        Ok(())
    }

    pub(super) fn selected(&self) -> Result<super::super::pixels::Offer> {
        self.selected.context("no compatible video offer")
    }

    pub(super) fn offer(&mut self, index: u32, next: u32, mut bytes: &[u8]) -> Result<()> {
        ensure!(self.bound && self.identified);
        ensure!(index == self.next && index < MAX_OFFERS && next == index + 1);
        let offer = parse_offer(pod(&mut bytes, OBJECT)?)?;
        ensure!(bytes.is_empty());
        self.next = next;
        // Prefer shared memory if the source offers both transports.
        if self.selected.is_none_or(|s| s.dma) {
            self.selected = offer.or(self.selected);
        }
        Ok(())
    }
}

// Use only an explicit default, never synthesize a value from range limits.
fn default_value(kind: u32, value: &[u8], expected: u32, size: usize) -> Result<&[u8]> {
    if kind == expected {
        ensure!(value.len() == size);
        return Ok(value);
    }
    ensure!(kind == CHOICE && value.len() >= 16 + size);
    ensure!(word(&value[4..])? == 0 && word(&value[8..])? as usize == size);
    ensure!(word(&value[12..])? == expected);
    let values = &value[16..];
    let first = &values[..size];
    match word(value)? {
        0 => ensure!(values.len() == size),
        3 => {
            ensure!(values.len() <= 65 * size && values.len().is_multiple_of(size));
            ensure!(values[size..].chunks_exact(size).any(|v| v == first));
        }
        1 if expected == RECTANGLE => {
            ensure!(values.len() == 3 * size);
            for offset in [0, 4] {
                let min = word(&values[size + offset..])?;
                let max = word(&values[2 * size + offset..])?;
                ensure!((min..=max).contains(&word(&first[offset..])?));
            }
        }
        _ => bail!("unsupported format choice"),
    }
    Ok(first)
}

fn parse_offer(mut object: &[u8]) -> Result<Option<super::super::pixels::Offer>> {
    ensure!(word(object)? == FORMAT && word(&object[4..])? == ENUM_FORMAT);
    object = &object[8..];
    let mut media = None;
    let mut subtype = None;
    let mut pixel = None;
    let mut size = None;
    let mut unsupported = false;
    let mut dma = false;
    let mut modifiers = vec![0];
    let mut range = None;
    let mut matrix = None;
    let mut transfer = None;
    let mut primaries = None;
    let mut count = 0;
    while !object.is_empty() {
        count += 1;
        ensure!(count <= 32 && object.len() >= 16);
        let key = word(object)?;
        let flags = word(&object[4..])?;
        let kind = word(&object[12..])?;
        object = &object[8..];
        let value = pod(&mut object, kind)?;
        match key {
            1 | 2 | VIDEO_FORMAT | VIDEO_RANGE | VIDEO_MATRIX | VIDEO_TRANSFER
            | VIDEO_PRIMARIES => {
                let field = match key {
                    1 => &mut media,
                    2 => &mut subtype,
                    VIDEO_RANGE => &mut range,
                    VIDEO_MATRIX => &mut matrix,
                    VIDEO_TRANSFER => &mut transfer,
                    VIDEO_PRIMARIES => &mut primaries,
                    _ => &mut pixel,
                };
                let id = word(default_value(kind, value, ID, 4)?)?;
                ensure!(field.replace(id).is_none());
            }
            VIDEO_SIZE => {
                let rect = default_value(kind, value, RECTANGLE, 8)?;
                ensure!(size.replace((word(rect)?, word(&rect[4..])?)).is_none());
            }
            VIDEO_MODIFIER => {
                ensure!(!dma);
                dma = true;
                let first = default_value(kind, value, 5, 8)?;
                modifiers[0] = u64::from_ne_bytes(first.try_into()?);
                if kind == CHOICE {
                    for &item in value[24..].as_chunks::<8>().0 {
                        let layout = u64::from_ne_bytes(item);
                        if !modifiers.contains(&layout) {
                            modifiers.push(layout);
                        }
                    }
                }
            }
            _ => unsupported |= flags & 8 != 0, // Unknown mandatory property.
        }
    }
    // Only raw video with an implemented decoder can be selected.
    if let (Some(2), Some(1), Some(format), Some((w, h))) = (media, subtype, pixel, size)
        && !unsupported
        && super::super::pixels::supported((format, w, h), range, matrix)
        && super::super::pixels::color_supported(format, range, matrix, transfer, primaries)
        && (1..=16384).contains(&w)
        && (1..=16384).contains(&h)
        && u64::from(w) * u64::from(h) <= 16_777_216
        && let Some(modifier) = modifiers
            .into_iter()
            .find(|&m| super::super::pixels::layout_supported(format, m))
    {
        return Ok(Some(super::super::pixels::Offer {
            format: (format, w, h),
            dma,
            modifier,
            range,
            matrix,
            transfer,
            primaries,
        }));
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(object: &[u8]) -> Result<Option<(u32, u32, u32)>> {
        Ok(parse_offer(object)?.map(|o| o.format))
    }

    fn bytes(values: &[u32]) -> Vec<u8> {
        values.iter().flat_map(|v| v.to_ne_bytes()).collect()
    }

    fn offer(pixel: u32, w: u32, h: u32) -> Vec<u8> {
        let mut data = bytes(&[FORMAT, ENUM_FORMAT]);
        for (key, id) in [(1, 2), (2, 1), (VIDEO_FORMAT, pixel)] {
            data.extend(bytes(&[key, 0, 4, ID, id, 0]));
        }
        data.extend(bytes(&[VIDEO_SIZE, 0, 8, RECTANGLE, w, h]));
        data
    }

    #[test]
    fn only_bounded_raw_video_is_selected() {
        let mut good = offer(8, 4096, 4096);
        assert_eq!(parse(&good).unwrap(), Some((8, 4096, 4096)));
        for bad in [
            offer(8, 4097, 4096),
            offer(8, 0, 10),
            offer(8, u32::MAX, 1),
            offer(2, 640, 481),
            offer(u32::MAX, 640, 480),
        ] {
            assert_eq!(parse(&bad).unwrap(), None);
        }
        for end in 0..good.len() {
            assert!(parse(&good[..end]).ok().flatten().is_none());
        }
        good.extend(bytes(&[VIDEO_MODIFIER, 8, 8, 5, 0, 0]));
        assert!(parse_offer(&good).unwrap().unwrap().dma);
        let last = good.len() - 1;
        good[last] = 1;
        assert_eq!(parse(&good).unwrap(), None);
        good.extend(bytes(&[VIDEO_SIZE, 0, 8, RECTANGLE, 2, 2]));
        assert!(parse(&good).is_err());
    }

    #[test]
    fn packed_formats_require_complete_pairs_and_compatible_colorimetry() {
        use pipewire::spa::{param::video::VideoFormat as Video, sys::*};

        for video in [
            Video::xRGB,
            Video::xBGR,
            Video::ARGB,
            Video::ABGR,
            Video::GRAY8,
        ] {
            let pixel = video.as_raw();
            assert_eq!(parse(&offer(pixel, 3, 1)).unwrap(), Some((pixel, 3, 1)));
        }
        for video in [Video::YUY2, Video::UYVY] {
            let pixel = video.as_raw();
            assert_eq!(parse(&offer(pixel, 3, 1)).unwrap(), None);
            let mut good = offer(pixel, 4, 1);
            assert_eq!(parse(&good).unwrap(), Some((pixel, 4, 1)));
            for (key, valid, alternative) in [
                (
                    VIDEO_MATRIX,
                    SPA_VIDEO_COLOR_MATRIX_BT601,
                    SPA_VIDEO_COLOR_MATRIX_BT709,
                ),
                (
                    VIDEO_RANGE,
                    SPA_VIDEO_COLOR_RANGE_16_235,
                    SPA_VIDEO_COLOR_RANGE_0_255,
                ),
            ] {
                let mut bad = good.clone();
                bad.extend(bytes(&[key, 0, 4, ID, u32::MAX, 0]));
                assert_eq!(parse(&bad).unwrap(), None);
                let mut other = good.clone();
                other.extend(bytes(&[key, 0, 4, ID, alternative, 0]));
                assert_eq!(parse(&other).unwrap(), Some((pixel, 4, 1)));
                good.extend(bytes(&[key, 0, 4, ID, valid, 0]));
                assert_eq!(parse(&good).unwrap(), Some((pixel, 4, 1)));
            }
        }
    }

    #[test]
    fn modifier_enum_falls_back_only_to_explicitly_offered_layouts() {
        let choices = |values: &[u32]| {
            let mut obj = offer(8, 4, 4);
            obj.extend(bytes(&[
                VIDEO_MODIFIER,
                24,
                16 + values.len() as u32 * 4,
                CHOICE,
            ]));
            obj.extend(bytes(&[3, 0, 8, 5]));
            obj.extend(bytes(values));
            parse_offer(&obj)
        };
        let bad = u32::MAX;
        let selected = choices(&[bad, bad, bad, bad, 0, 0]).unwrap().unwrap();
        assert!(selected.dma);
        assert_eq!(selected.modifier, 0);
        assert!(choices(&[bad, bad, bad, bad]).unwrap().is_none());
        assert!(choices(&[bad, bad, 0, 0]).is_err());
    }

    #[test]
    fn choice_default_must_be_offered() {
        let limits = bytes(&[1, 0, 8, RECTANGLE, 320, 240, 1, 1, 640, 480]);
        assert!(default_value(CHOICE, &limits, RECTANGLE, 8).is_ok());
        let invalid = bytes(&[1, 0, 8, RECTANGLE, 320, 481, 1, 1, 640, 480]);
        assert!(default_value(CHOICE, &invalid, RECTANGLE, 8).is_err());
        let invalid = bytes(&[3, 0, 4, ID, 15, 5, 8]);
        assert!(default_value(CHOICE, &invalid, ID, 4).is_err());
    }

    #[test]
    fn no_selection_before_binding_and_node_info() {
        let mut negotiation = Negotiation::default();
        let video = offer(8, 640, 480);
        let mut event = bytes(&[video.len() as u32, OBJECT]);
        event.extend(video);
        assert!(negotiation.offer(0, 1, &event).is_err());
        negotiation.bind().unwrap();
        assert!(negotiation.offer(0, 1, &event).is_err());
        assert!(negotiation.selected().is_err());
        negotiation.identified = true;
        negotiation.offer(0, 1, &event).unwrap();
        assert_eq!(negotiation.selected().unwrap().format, (8, 640, 480));
        assert!(negotiation.offer(0, 1, &event).is_err());
        for index in 1..MAX_OFFERS {
            negotiation.offer(index, index + 1, &event).unwrap();
        }
        assert!(
            negotiation
                .offer(MAX_OFFERS, MAX_OFFERS + 1, &event)
                .is_err()
        );
    }
}
