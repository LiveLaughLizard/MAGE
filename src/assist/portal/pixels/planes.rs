//! Read only the chunks owned by this dequeued buffer. Never infer the
//! distance between planes from the luma stride across separate blocks.
use super::*;
use spa::buffer::{Data, DataType};
use std::os::fd::RawFd;

fn count(pixel: Video) -> usize {
    match pixel {
        Video::I420 | Video::YV12 => 3,
        Video::NV12 | Video::NV21 => 2,
        _ => 1,
    }
}

pub(super) fn configure(stream: &pw::stream::Stream, offer: Offer) -> Result<()> {
    let fmt = offer.format;
    #[cfg(assist_gpu)]
    if gpu::available() {
        let n = if offer.modifier == 0 {
            count(Video::from_raw(fmt.0))
        } else {
            gpu::count(fmt.0, offer.modifier).context("Unsupported GPU layout.")?
        };
        return gpu::configure(stream, n);
    }
    ensure!(offer.modifier == 0);
    use spa::pod::{ChoiceValue, Object, Property, Value};
    use spa::utils::{Choice, ChoiceEnum, ChoiceFlags, SpaTypes};
    let mask = 1 << DataType::DmaBuf.as_raw();
    let params = Object {
        type_: SpaTypes::ObjectParamBuffers.as_raw(),
        id: spa::param::ParamType::Buffers.as_raw(),
        properties: vec![
            Property::new(
                spa::sys::SPA_PARAM_BUFFERS_blocks,
                Value::Int(count(Video::from_raw(fmt.0)) as i32),
            ),
            Property::new(
                spa::sys::SPA_PARAM_BUFFERS_dataType,
                Value::Choice(ChoiceValue::Int(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Flags {
                        default: mask,
                        flags: vec![],
                    },
                ))),
            ),
        ],
    };
    let bytes = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &Value::Object(params),
    )
    .map_err(|_| anyhow::anyhow!("Invalid DMA-BUF request."))?
    .0
    .into_inner();
    stream.update_params(&mut [Pod::from_bytes(&bytes).context("Invalid buffer request.")?])?;
    Ok(())
}

type Plane<'a> = (usize, &'a [u8]);

fn fits((stride, bytes): Plane<'_>, width: usize, rows: usize) -> Option<()> {
    let end = stride
        .checked_mul(rows.checked_sub(1)?)?
        .checked_add(width)?;
    (stride >= width && bytes.len() >= end).then_some(())
}

pub(super) fn convert(offer: Offer, planes: &[Plane<'_>]) -> Option<RgbaImage> {
    let fmt @ (pixel, w, h) = offer.format;
    if let &[(stride, data)] = planes {
        return decode_frame(offer, stride.try_into().ok()?, data);
    }
    let pixel = Video::from_raw(pixel);
    if !planar(pixel)
        || planes.len() != count(pixel)
        || !supported(fmt, offer.range, offer.matrix)
        || w == 0
        || h == 0
        || u64::from(w) * u64::from(h) > 16_777_216
    {
        return None;
    }
    let (ys, y) = planes[0];
    fits(planes[0], w as usize, h as usize)?;
    let step = if planes.len() == 2 { 2 } else { 1 };
    for &plane in &planes[1..] {
        fits(plane, w as usize / 2 * step, h as usize / 2)?;
    }
    let (as_, a) = planes[1];
    let (bs, b) = if step == 2 { (as_, &a[1..]) } else { planes[2] };
    let swap = matches!(pixel, Video::YV12 | Video::NV21);
    let rgb = converter(offer)?;
    let mut rgba = RgbaImage::new(w, h);
    for (row, dst) in rgba.rows_mut().enumerate() {
        for (col, out) in dst.enumerate() {
            let i = col / 2 * step;
            let first = a[row / 2 * as_ + i];
            let second = b[row / 2 * bs + i];
            let (u, v) = if swap {
                (second, first)
            } else {
                (first, second)
            };
            *out = image::Rgba(rgb(y[row * ys + col], u, v));
        }
    }
    Some(rgba)
}

// Only image planes remain after validating any pair of sync descriptors.
pub(super) fn valid_blocks(offer: Offer, data: &[Data]) -> bool {
    let expected = if offer.modifier == 0 {
        count(Video::from_raw(offer.format.0))
    } else {
        #[cfg(assist_gpu)]
        {
            gpu::count(offer.format.0, offer.modifier).unwrap_or(0)
        }
        #[cfg(not(assist_gpu))]
        return false;
    };
    (data.len() == expected || (!offer.dma && data.len() == 1))
        && data.iter().all(|p| {
            !p.as_raw().chunk.is_null()
                && match p.type_() {
                    DataType::MemFd | DataType::MemPtr => !offer.dma,
                    DataType::DmaBuf => {
                        offer.dma && p.flags().contains(spa::buffer::DataFlags::READABLE)
                    }
                    _ => false,
                }
        })
}

pub(super) fn receive(
    stream: &pw::stream::Stream,
    offer: Offer,
    wanted: bool,
) -> Result<Option<(u32, RgbaImage)>> {
    // The safe Buffer wrapper hides spa_buffer.metas. Keep the raw buffer
    // dequeued through acquire, readback and release, including skipped frames.
    let buffer = unsafe { stream.dequeue_raw_buffer() };
    if buffer.is_null() {
        return Ok(None);
    }
    let result = (|| {
        let raw = unsafe { (*buffer).buffer.as_ref() }.context("Missing SPA buffer.")?;
        ensure!((1..=6).contains(&raw.n_datas) && !raw.datas.is_null());
        #[cfg(assist_gpu)]
        let fence = gpu::Fence::acquire(raw)?;
        #[cfg(assist_gpu)]
        let extra = fence.blocks();
        #[cfg(not(assist_gpu))]
        let extra = 0;
        // Data is repr(transparent) over spa_data, owned by this buffer.
        let data = unsafe {
            std::slice::from_raw_parts(raw.datas.cast::<Data>(), raw.n_datas as usize - extra)
        };
        let frame = (|| {
            ensure!(extra == 0 || offer.dma);
            ensure!(valid_blocks(offer, data));
            if !wanted
                || data
                    .iter()
                    .any(|p| p.chunk().size() == 0 || p.chunk().as_raw().flags != 0)
            {
                return Ok(None);
            }
            #[cfg(assist_gpu)]
            if offer.modifier != 0 {
                return gpu::read(offer, data)
                    .map(Some)
                    .context("GPU import failed.");
            }
            read(offer, data).map(Some).context("Invalid image plane.")
        })();
        #[cfg(assist_gpu)]
        fence.release(raw)?;
        frame?
            .map(|image| unsafe { transform::apply(raw, image) })
            .transpose()
    })();
    unsafe { stream.queue_raw_buffer(buffer) };
    result
}

pub(super) fn read(offer: Offer, data: &[Data]) -> Option<RgbaImage> {
    if offer.modifier != 0 {
        return None;
    }
    valid_blocks(offer, data).then_some(())?;
    let mut budget = 128 * 1024 * 1024usize;
    let mut blocks = Vec::new();
    for plane in data {
        let chunk = plane.chunk();
        let stride = usize::try_from(chunk.stride()).ok()?;
        let start = chunk.offset() as usize;
        let end = start.checked_add(chunk.size() as usize)?;
        budget = budget.checked_sub(end)?;
        let raw = plane.as_raw();
        if end > raw.maxsize as usize || stride == 0 {
            return None;
        }
        let bytes = match (offer.dma, plane.type_()) {
            (false, DataType::MemFd | DataType::MemPtr) => {
                // SPA can map multiple planes into the same allocation.
                // Do not construct overlapping mutable Data::data() slices.
                if raw.data.is_null() || end > isize::MAX as usize {
                    return None;
                }
                // The stream keeps the mapped block valid until requeue.
                let bytes = unsafe { std::slice::from_raw_parts(raw.data.cast::<u8>(), end) };
                std::borrow::Cow::Borrowed(&bytes[start..])
            }
            (true, DataType::DmaBuf) => std::borrow::Cow::Owned(import(
                raw.fd.try_into().ok()?,
                raw.mapoffset as usize,
                start,
                end,
            )?),
            _ => return None,
        };
        blocks.push((stride, bytes));
    }
    let planes: Vec<_> = blocks.iter().map(|(s, b)| (*s, b.as_ref())).collect();
    convert(offer, &planes)
}

fn sync(fd: RawFd, flags: u64) -> bool {
    // Linux dma-buf.h: the ioctl takes a pointer to one u64 of access flags.
    for _ in 0..4 {
        if unsafe { libc::ioctl(fd, libc::_IOW::<u64>(b'b' as u32, 0), &flags) } == 0 {
            return true;
        }
        if !matches!(
            std::io::Error::last_os_error().raw_os_error(),
            Some(libc::EINTR | libc::EAGAIN)
        ) {
            break;
        }
    }
    false
}

fn import(fd: RawFd, offset: usize, start: usize, end: usize) -> Option<Vec<u8>> {
    const READ: u64 = 1;
    const END: u64 = 4;
    if fd < 0 || start >= end || end > 128 * 1024 * 1024 {
        return None;
    }
    let limit = offset.checked_add(end)?;
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // The stream owns the descriptor until the process callback returns.
    // Implicit producer fences must signal before cache synchronization.
    // Never wait indefinitely on the PipeWire loop or map past the real fd.
    let size = unsafe { libc::lseek(fd, 0, libc::SEEK_END) };
    if size < 0
        || unsafe { libc::lseek(fd, 0, libc::SEEK_SET) } != 0
        || limit > usize::try_from(size).ok()?
        || unsafe { libc::poll(&mut poll, 1, 30) } != 1
        || poll.revents != libc::POLLIN
    {
        return None;
    }
    let mut bytes = vec![0; end - start];
    // Map only the page-aligned SPA region. No pointer or borrowed slice
    // escapes the START/END pair, even if the exporter rejects END.
    unsafe {
        let ptr = libc::mmap(
            std::ptr::null_mut(),
            end,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            offset as libc::off_t,
        );
        if ptr == libc::MAP_FAILED {
            return None;
        }
        let ok = !ptr.is_null() && sync(fd, READ) && {
            std::ptr::copy_nonoverlapping(
                ptr.cast::<u8>().add(start),
                bytes.as_mut_ptr(),
                bytes.len(),
            );
            sync(fd, READ | END)
        };
        (libc::munmap(ptr, end) == 0 && ok).then_some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    #[test]
    fn separate_strides_and_boundaries() {
        let y = [81, 81, 0, 81, 81, 0, 41, 41, 0, 41, 41];
        let u = [90, 0, 0, 240];
        let v = [240, 0, 110];
        let uv = [90, 240, 0, 0, 240, 110];
        let vu = [240, 90, 0, 0, 110, 240];
        let y: Plane = (3, &y);
        let u: Plane = (3, &u);
        let v: Plane = (2, &v);
        for (pixel, mut planes) in [
            (Video::I420, vec![y, u, v]),
            (Video::YV12, vec![y, v, u]),
            (Video::NV12, vec![y, (4, &uv[..])]),
            (Video::NV21, vec![y, (4, &vu[..])]),
        ] {
            let fmt = (pixel.as_raw(), 2, 4);
            let offer = test_offer(fmt, false);
            let image = convert(offer, &planes).unwrap();
            assert_eq!(image.get_pixel(1, 1).0, [255, 0, 0, 255]);
            assert_eq!(image.get_pixel(0, 3).0, [0, 0, 255, 255]);
            for i in 0..planes.len() {
                let (stride, buf) = planes[i];
                planes[i].1 = &buf[..buf.len() - 1];
                assert!(convert(offer, &planes).is_none());
                planes[i] = (usize::MAX, buf);
                assert!(convert(offer, &planes).is_none());
                planes[i] = (stride, buf);
            }
            planes.push(y);
            assert!(convert(offer, &planes).is_none());
            planes[0].0 = 1;
            planes.pop();
            assert!(convert(offer, &planes).is_none());
        }
    }

    #[test]
    fn linear_modifier_is_mandatory_and_not_a_memory_fallback() {
        let fmt = (Video::NV12.as_raw(), 2, 2);
        for dma in [false, true] {
            let bytes = request(fmt, dma).unwrap();
            let pod = Pod::from_bytes(&bytes);
            assert!(matches_offer(pod, fmt, dma));
            assert!(!matches_offer(pod, fmt, !dma));
        }
        let file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        assert!(import(file.as_raw_fd(), 0, 0, 4).is_none());
        assert!(import(-1, 0, 0, 4).is_none());
    }

    #[test]
    #[ignore = "Requires Linux /dev/udmabuf access."]
    fn kernel_linear_dma_planes() {
        use std::os::unix::fs::FileExt;
        #[repr(C)]
        struct Create {
            memfd: u32,
            flags: u32,
            offset: u64,
            size: u64,
        }
        let device = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open("/dev/udmabuf")
            .unwrap();
        let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as u64;
        let make = |data: &[u8]| {
            // UDMABUF_CREATE exports a sealed, page-sized memfd as a new descriptor.
            unsafe {
                let fd = libc::memfd_create(
                    c"plane".as_ptr(),
                    libc::MFD_ALLOW_SEALING | libc::MFD_CLOEXEC,
                );
                assert!(fd >= 0);
                let file = std::fs::File::from_raw_fd(fd);
                file.set_len(page).unwrap();
                file.write_all_at(data, 7).unwrap();
                assert_eq!(libc::fcntl(fd, libc::F_ADD_SEALS, libc::F_SEAL_SHRINK), 0);
                let arg = Create {
                    memfd: fd as u32,
                    flags: 1,
                    offset: 0,
                    size: page,
                };
                let dma = libc::ioctl(
                    device.as_raw_fd(),
                    libc::_IOW::<Create>(b'u' as u32, 0x42),
                    &arg,
                );
                assert!(dma >= 0, "{}", std::io::Error::last_os_error());
                OwnedFd::from_raw_fd(dma)
            }
        };
        let y = make(&[81, 81, 0, 81, 81]);
        let uv = make(&[90, 240]);
        let mut chunks = [spa::sys::spa_chunk {
            offset: 7,
            size: 5,
            stride: 3,
            flags: 0,
        }; 2];
        chunks[1].size = 2;
        chunks[1].stride = 2;
        let mut blocks = [0, 1].map(|i| spa::sys::spa_data {
            type_: DataType::DmaBuf.as_raw(),
            flags: 1,
            fd: [y.as_raw_fd(), uv.as_raw_fd()][i].into(),
            mapoffset: 0,
            maxsize: page as u32,
            data: std::ptr::null_mut(),
            chunk: &mut chunks[i],
        });
        let offer = test_offer((Video::NV12.as_raw(), 2, 2), true);
        // Data is repr(transparent) over spa_data; both chunks and fds outlive the read.
        let frame = |blocks: &mut [spa::sys::spa_data; 2]| unsafe {
            read(offer, &*std::ptr::from_mut(blocks).cast::<[Data; 2]>())
        };
        for _ in 0..2 {
            assert_eq!(
                frame(&mut blocks).unwrap().get_pixel(1, 1).0,
                [255, 0, 0, 255]
            );
        }
        blocks[1].mapoffset = page as u32;
        assert!(frame(&mut blocks).is_none());
        blocks[1].mapoffset = 0;
        blocks[1].maxsize = 8;
        assert!(frame(&mut blocks).is_none());
        blocks[1].type_ = DataType::MemFd.as_raw();
        assert!(frame(&mut blocks).is_none());
    }

    #[test]
    fn independent_memory_chunks_do_not_borrow_padding_or_sync_blocks() {
        let mut y = [0u8, 81, 81, 0, 81, 81];
        let mut uv = [0u8, 0, 90, 240];
        let mut chunks = [
            spa::sys::spa_chunk {
                offset: 1,
                size: 5,
                stride: 3,
                flags: 0,
            },
            spa::sys::spa_chunk {
                offset: 2,
                size: 2,
                stride: 2,
                flags: 0,
            },
        ];
        let mut blocks = [0, 1].map(|i| spa::sys::spa_data {
            type_: DataType::MemPtr.as_raw(),
            flags: 1,
            fd: -1,
            mapoffset: 0,
            maxsize: [6, 4][i],
            data: [y.as_mut_ptr(), uv.as_mut_ptr()][i].cast(),
            chunk: &mut chunks[i],
        });
        let offer = test_offer((Video::NV12.as_raw(), 2, 2), false);
        // Both arrays and their chunks are live for the entire call.
        let frame = |blocks: &[spa::sys::spa_data; 2]| unsafe {
            read(offer, &*std::ptr::from_ref(blocks).cast::<[Data; 2]>())
        };
        assert_eq!(frame(&blocks).unwrap().get_pixel(1, 1).0, [255, 0, 0, 255]);
        blocks[1].maxsize = 3;
        assert!(frame(&blocks).is_none());
        blocks[1].maxsize = 4;
        blocks[1].chunk = std::ptr::null_mut();
        assert!(frame(&blocks).is_none());
        blocks[1].type_ = spa::sys::SPA_DATA_SyncObj;
        assert!(frame(&blocks).is_none());
    }
}
