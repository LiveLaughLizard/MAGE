//! Restore the display orientation before publishing any pixels.
use super::*;
use spa::sys;

pub(super) fn configure(stream: &pw::stream::Stream, offer: Offer) -> Result<()> {
    if offer.dma {
        #[cfg(assist_gpu)]
        if gpu::available() {
            return planes::configure(stream, offer);
        }
        planes::configure(stream, offer)?;
    }
    use spa::pod::{Object, Property, Value};
    let meta = Object {
        type_: spa::utils::SpaTypes::ObjectParamMeta.as_raw(),
        id: spa::param::ParamType::Meta.as_raw(),
        properties: vec![
            Property::new(
                sys::SPA_PARAM_META_type,
                Value::Id(spa::utils::Id(sys::SPA_META_VideoTransform)),
            ),
            Property::new(sys::SPA_PARAM_META_size, Value::Int(4)),
        ],
    };
    let bytes = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &Value::Object(meta),
    )
    .map_err(|_| anyhow::anyhow!("Cannot request video orientation."))?
    .0
    .into_inner();
    stream.update_params(&mut [Pod::from_bytes(&bytes).context("Invalid metadata request.")?])?;
    Ok(())
}

// The caller holds the dequeued buffer and its metadata until this returns.
pub(super) unsafe fn apply(raw: &sys::spa_buffer, image: RgbaImage) -> Result<(u32, RgbaImage)> {
    let metas = if raw.n_metas == 0 {
        &[]
    } else {
        ensure!(raw.n_metas <= 64 && !raw.metas.is_null());
        unsafe { std::slice::from_raw_parts(raw.metas, raw.n_metas as usize) }
    };
    let mut orientation = None;
    for meta in metas {
        if meta.type_ == sys::SPA_META_VideoTransform {
            ensure!(orientation.is_none() && meta.size == 4 && !meta.data.is_null());
            orientation = Some(unsafe { meta.data.cast::<u32>().read_unaligned() });
        }
    }
    let value = orientation.unwrap_or_default();
    Ok((value, restore(image, value)?))
}

fn restore(image: RgbaImage, value: u32) -> Result<RgbaImage> {
    ensure!(value < 8, "Unknown display transform.");
    if value == 0 {
        return Ok(image);
    }
    let (w, h) = image.dimensions();
    let (width, height) = if value & 1 == 0 { (w, h) } else { (h, w) };
    // SPA records the transform already applied to the buffer. Undo the
    // counterclockwise rotation first and the optional horizontal flip last.
    Ok(RgbaImage::from_fn(width, height, |x, y| {
        let x = if value & 4 == 0 { x } else { width - 1 - x };
        let (x, y) = match value & 3 {
            0 => (x, y),
            1 => (y, h - 1 - x),
            2 => (w - 1 - x, h - 1 - y),
            _ => (w - 1 - y, x),
        };
        *image.get_pixel(x, y)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restores_all_eight_spa_orientations() {
        let image = RgbaImage::from_fn(3, 2, |x, y| image::Rgba([(1 + x + y * 3) as u8; 4]));
        for (value, expected) in [
            "123456", "415263", "654321", "362514", "321654", "142536", "456123", "635241",
        ]
        .into_iter()
        .enumerate()
        {
            let result = restore(image.clone(), value as u32).unwrap();
            assert_eq!(result.width(), if value % 2 == 0 { 3 } else { 2 });
            let pixels: String = result.pixels().map(|p| char::from(b'0' + p[0])).collect();
            assert_eq!(pixels, expected);
        }
        assert!(restore(image, 8).is_err());
    }

    #[test]
    fn same_size_transform_change_discards_pending_pixels_permanently() {
        let mut state = Delivery::default();
        state.queue(0, RgbaImage::new(2, 2));
        assert!(state.pending.is_some());
        state.queue(2, RgbaImage::new(2, 2));
        state.queue(0, RgbaImage::new(2, 2));
        assert!(state.failure.is_some() && state.pending.is_none());
    }

    #[test]
    fn rejects_duplicate_or_truncated_orientation() {
        let mut value = 1u32;
        let mut metas = [sys::spa_meta {
            type_: sys::SPA_META_VideoTransform,
            size: 4,
            data: std::ptr::from_mut(&mut value).cast(),
        }; 2];
        let mut raw: sys::spa_buffer = unsafe { std::mem::zeroed() };
        raw.metas = metas.as_mut_ptr();
        let read = |raw: &sys::spa_buffer| unsafe { apply(raw, RgbaImage::new(2, 1)) };
        raw.n_metas = 2;
        assert!(read(&raw).is_err());
        raw.n_metas = 1;
        assert_eq!(read(&raw).unwrap().1.dimensions(), (1, 2));
        metas[0].size = 2;
        raw.metas = metas.as_mut_ptr();
        assert!(read(&raw).is_err());
    }
}
