use super::{Encoded, Format, Mode, Settings};
use image::{
    AnimationDecoder, DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits,
    codecs::{
        gif::GifDecoder,
        png::{CompressionType, FilterType, PngEncoder},
        webp::WebPEncoder,
    },
};
use jpeg_encoder::{ChromaSubsamplingMethod, ColorType, Encoder, SamplingFactor};
use std::{io::Cursor, sync::Arc};
use zune_jpeg::{
    JpegDecoder,
    zune_core::{bytestream::ZCursor, options::DecoderOptions},
};

struct PngChunks<'a> {
    before_idat: &'a [u8],
    idat: &'a [u8],
    after_idat: &'a [u8],
    keep_format: bool,
}

impl<'a> PngChunks<'a> {
    fn read(raw: &'a [u8]) -> Option<Self> {
        let mut chunks = raw.get(8..)?;
        let mut idat = None::<std::ops::Range<usize>>;
        let mut keep_format = false;
        loop {
            let (header, rest) = chunks.split_at_checked(8)?;
            let size = usize::try_from(u32::from_be_bytes(*header.first_chunk()?)).ok()?;
            let next = rest.get(size.checked_add(4)?..)?;
            match header.get(4..)? {
                b"IEND" => break,
                b"IDAT" => {
                    let start = raw.len() - chunks.len();
                    let end = raw.len() - next.len();
                    if let Some(range) = &mut idat {
                        if start != range.end {
                            return None;
                        }
                        range.end = end;
                    } else {
                        idat = Some(start..end);
                    }
                }
                b"iCCP" | b"eXIf" | b"cICP" | b"gAMA" | b"cHRM" | b"sRGB" | b"sBIT" | b"bKGD"
                | b"mDCv" | b"cLLi" => keep_format = true,
                b"IHDR" | b"PLTE" | b"tRNS" | b"tIME" => {}
                // Do not rewrite APNG or an unfamiliar chunk marked unsafe to copy.
                [.., last] if last.is_ascii_lowercase() => {}
                _ => return None,
            }
            chunks = next;
        }
        let range = idat?;
        Some(Self {
            before_idat: raw.get(..range.start)?,
            idat: raw.get(range.clone())?,
            after_idat: raw.get(range.end..)?,
            keep_format,
        })
    }
}

// JPEG subsampling is relative to the chroma components, not the largest factor in the frame.
fn jpeg_sampling(raw: &[u8]) -> Option<SamplingFactor> {
    let mut bytes = raw.strip_prefix(&[0xff, 0xd8])?;
    loop {
        bytes = bytes.strip_prefix(&[0xff])?;
        while let Some(rest) = bytes.strip_prefix(&[0xff]) {
            bytes = rest;
        }
        let (&marker, segment) = bytes.split_first()?;
        if marker == 0xda || marker == 0xd9 {
            return None;
        }
        let len = usize::from(u16::from_be_bytes(*segment.first_chunk()?));
        let (header, rest) = segment.split_at_checked(len)?;
        let frame = header.get(2..)?;
        if matches!(marker, 0xc0..=0xc2) {
            let [_, _, _, _, _, 3, _, y, _, _, cb, _, _, cr, _] = frame else {
                return None;
            };
            if cb != cr {
                return None;
            }
            let ratio = |a: u8, b: u8| match (a, b) {
                (1..=4, 1..=4) if a == b => Some(1),
                (2, 1) | (4, 2) => Some(2),
                _ => None,
            };
            return SamplingFactor::from_factors(ratio(y >> 4, cb >> 4)?, ratio(y & 15, cb & 15)?);
        }
        bytes = rest;
    }
}

fn resize_attachment(img: DynamicImage, side: u32) -> DynamicImage {
    let filter = image::imageops::FilterType::Lanczos3;
    if !img.color().has_alpha() {
        return img.resize(side, side, filter);
    }
    // Lanczos expects premultiplied colors. The encoders expect straight alpha.
    let mut rgba = img.into_rgba8();
    for pixel in rgba.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        let premultiply = |v: u8| ((u16::from(v) * u16::from(a) + 127) / 255) as u8;
        pixel.0 = [premultiply(r), premultiply(g), premultiply(b), a];
    }
    let mut resized = DynamicImage::ImageRgba8(rgba)
        .resize(side, side, filter)
        .into_rgba8();
    for pixel in resized.pixels_mut() {
        let [r, g, b, a] = pixel.0;
        if a != 0 && a != 255 {
            let alpha = u16::from(a);
            let restore = |v: u8| ((u16::from(v) * 255 + alpha / 2) / alpha).min(255) as u8;
            pixel.0 = [restore(r), restore(g), restore(b), a];
        }
    }
    DynamicImage::ImageRgba8(resized)
}

const DECODE_FAILED: &str = "解码失败，请检查图片是否损坏";
const ENCODE_FAILED: &str = "编码失败";

pub(super) fn encode(
    raw: &[u8],
    mime: &'static str,
    cfg: Settings,
    webp: bool,
) -> Result<Encoded, &'static str> {
    let fmt = image::guess_format(raw).map_err(|_| DECODE_FAILED)?;
    if fmt.to_mime_type() != mime {
        return Err("格式与声明不符");
    }
    let reader = || ImageReader::with_format(Cursor::new(raw), fmt);
    let (w, h) = reader().into_dimensions().map_err(|_| DECODE_FAILED)?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 40_000_000 {
        return Err("尺寸无效或超过 4000 万像素");
    }
    if raw.len() < cfg.min_bytes as usize
        && (cfg.mode == Mode::Lossless || w.max(h) <= cfg.max_side)
    {
        return Ok(Encoded::kept(mime, "threshold"));
    }
    let lossless = cfg.mode == Mode::Lossless;
    let protected_png = if fmt == ImageFormat::Png && lossless {
        let Some(chunks) = PngChunks::read(raw) else {
            return Ok(Encoded::kept(mime, "protectedPng"));
        };
        Some(chunks).filter(|chunks| chunks.keep_format)
    } else {
        None
    };
    if fmt == ImageFormat::WebP
        && image::codecs::webp::WebPDecoder::new(Cursor::new(raw))
            .map_err(|_| DECODE_FAILED)?
            .has_animation()
    {
        return Ok(Encoded::kept(mime, "animated"));
    }
    let mut limit = Limits::default();
    limit.max_alloc = Some(192 * 1024 * 1024);
    let lossy_png = fmt == ImageFormat::Png && !lossless;
    let mut dec: Box<dyn ImageDecoder> = if lossy_png {
        let png = image::codecs::png::PngDecoder::with_limits(Cursor::new(raw), limit.clone())
            .map_err(|_| DECODE_FAILED)?;
        if png.is_apng().map_err(|_| DECODE_FAILED)? {
            return Ok(Encoded::kept(mime, "animated"));
        }
        if limit.max_alloc.is_some_and(|max| png.total_bytes() > max) {
            return Err("解码内存超过 192 MiB");
        }
        Box::new(png)
    } else {
        let mut rd = reader();
        rd.limits(limit.clone());
        Box::new(rd.into_decoder().map_err(|_| DECODE_FAILED)?)
    };
    if !lossy_png
        && !matches!(
            dec.color_type(),
            image::ColorType::Rgb8
                | image::ColorType::Rgba8
                | image::ColorType::L8
                | image::ColorType::La8
        )
    {
        return Ok(Encoded::kept(mime, "colorType"));
    }
    let mut sampling = SamplingFactor::R_4_4_4;
    let mut orientation = image::metadata::Orientation::NoTransforms;
    let (icc, exif) = if !lossless && matches!(fmt, ImageFormat::Png | ImageFormat::WebP) {
        // Bake the display orientation into pixels before dropping metadata.
        orientation = dec.orientation().map_err(|_| DECODE_FAILED)?;
        (None, None)
    } else if fmt == ImageFormat::Jpeg && !lossless {
        let options = DecoderOptions::default()
            .set_max_width(w as usize)
            .set_max_height(h as usize)
            .set_strict_mode(false);
        let mut jpeg = JpegDecoder::new_with_options(ZCursor::new(raw), options);
        jpeg.decode_headers().map_err(|_| DECODE_FAILED)?;
        let info = jpeg.info().ok_or("缺少图片数据")?;
        let icc = jpeg.icc_profile();
        if info.components > 3
            || info.multi_picture_information.is_some()
            || !info.gain_map_info.is_empty()
            || info.xmp_data.is_some()
            || info.extended_xmp.is_some()
            || (icc.is_none() && memchr::memmem::find(raw, b"ICC_PROFILE\0").is_some())
        {
            return Ok(Encoded::kept(mime, "metadata"));
        }
        sampling = jpeg_sampling(raw).unwrap_or(SamplingFactor::R_4_4_4);
        (icc, info.exif_data)
    } else {
        if protected_png.is_none()
            && (dec.icc_profile().map_err(|_| DECODE_FAILED)?.is_some()
                || dec.exif_metadata().map_err(|_| DECODE_FAILED)?.is_some())
        {
            return Ok(Encoded::kept(mime, "metadata"));
        }
        (None, None)
    };
    let mut img = if fmt == ImageFormat::Gif {
        let mut gif = GifDecoder::new(Cursor::new(raw)).map_err(|_| DECODE_FAILED)?;
        gif.set_limits(limit).map_err(|_| DECODE_FAILED)?;
        let mut frames = gif.into_frames();
        let first = frames
            .next()
            .ok_or("缺少图片数据")?
            .map_err(|_| DECODE_FAILED)?;
        if frames.next().is_some() {
            return Ok(Encoded::kept(mime, "animated"));
        }
        DynamicImage::ImageRgba8(first.into_buffer())
    } else {
        DynamicImage::from_decoder(dec).map_err(|_| DECODE_FAILED)?
    };
    img.apply_orientation(orientation);
    let resized = !lossless && w.max(h) > cfg.max_side;
    if resized {
        img = resize_attachment(img, cfg.max_side);
    }
    let mut out = Vec::new();
    let target = if lossless && webp && protected_png.is_none() {
        "image/webp"
    } else if lossless || cfg.format == Format::Png {
        "image/png"
    } else {
        "image/jpeg"
    };
    if target == "image/jpeg" {
        if webp
            && cfg.format == Format::Auto
            && img.as_luma8().is_none()
            && img.width().max(img.height()) <= 16_383
        {
            let mut config = webpx::EncoderConfig::new().quality(f32::from(cfg.quality));
            if let Some(profile) = &icc {
                config = config.icc_profile(profile.as_slice());
            }
            if let Some(metadata) = &exif {
                config = config.exif(metadata.as_slice());
            }
            let encoded = if img.color().has_alpha() {
                let rgba = img.into_rgba8();
                let result =
                    config.encode_rgba(&rgba, rgba.width(), rgba.height(), webpx::Unstoppable);
                img = DynamicImage::ImageRgba8(rgba);
                result
            } else {
                let rgb = img.into_rgb8();
                let result = config.encode_rgb(&rgb, rgb.width(), rgb.height(), webpx::Unstoppable);
                img = DynamicImage::ImageRgb8(rgb);
                result
            };
            let bytes = encoded.map_err(|_| "的 WebP 编码失败")?;
            if bytes.len() < raw.len() {
                return Ok(Encoded {
                    mime: "image/webp",
                    bytes: Some(Arc::from(bytes)),
                    reason: if resized { "resized" } else { "lossy" },
                });
            }
        }
        if img.color().has_alpha() {
            let mut rgba = img.into_rgba8();
            for p in rgba.pixels_mut() {
                let [r, g, b, a] = p.0;
                let blend = |v: u8| {
                    ((u32::from(v) * u32::from(a) + 255 * (255 - u32::from(a)) + 127) / 255) as u8
                };
                *p = image::Rgba([blend(r), blend(g), blend(b), 255]);
            }
            img = DynamicImage::ImageRgba8(rgba)
        }
        let mut encoder = Encoder::new(&mut out, cfg.quality);
        encoder.set_sampling_factor(sampling);
        encoder.set_chroma_subsampling_method(ChromaSubsamplingMethod::Average);
        // Progressive coding buffers the full coefficient planes. Stream oversized images instead.
        if img.width().next_multiple_of(16) * img.height().next_multiple_of(16) <= 4096 * 4096 {
            encoder.set_progressive(true);
            encoder.set_optimized_huffman_tables(true);
        }
        if let Some(profile) = icc {
            encoder
                .add_icc_profile(&profile)
                .map_err(|_| ENCODE_FAILED)?;
        }
        if let Some(metadata) = exif {
            encoder
                .add_exif_metadata(&metadata)
                .map_err(|_| ENCODE_FAILED)?;
        }
        let width = u16::try_from(img.width()).map_err(|_| ENCODE_FAILED)?;
        let height = u16::try_from(img.height()).map_err(|_| ENCODE_FAILED)?;
        if let Some(gray) = img.as_luma8() {
            encoder.encode(gray, width, height, ColorType::Luma)
        } else {
            encoder.encode(&img.into_rgb8(), width, height, ColorType::Rgb)
        }
        .map_err(|_| ENCODE_FAILED)?;
    } else if target == "image/webp" {
        let pixels = img.to_rgba8();
        WebPEncoder::new_lossless(&mut out)
            .write_image(
                pixels.as_raw(),
                img.width(),
                img.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|_| ENCODE_FAILED)?;
    } else {
        let mut encoder =
            PngEncoder::new_with_quality(&mut out, CompressionType::Best, FilterType::Adaptive);
        if let Some(profile) = icc {
            encoder
                .set_icc_profile(profile)
                .map_err(|_| ENCODE_FAILED)?;
        }
        if let Some(metadata) = exif {
            encoder
                .set_exif_metadata(metadata)
                .map_err(|_| ENCODE_FAILED)?;
        }
        encoder
            .write_image(
                img.as_bytes(),
                img.width(),
                img.height(),
                img.color().into(),
            )
            .map_err(|_| ENCODE_FAILED)?;
    }
    if let Some(original) = protected_png {
        let new = PngChunks::read(&out).ok_or("PNG 编码结果无效")?;
        // Replace only pixel data, and only when the full PNG header still agrees.
        // This keeps color and orientation chunks byte for byte.
        if original.before_idat.first_chunk::<33>() != new.before_idat.first_chunk::<33>() {
            return Ok(Encoded::kept(mime, "protectedPng"));
        }
        if new.idat.len() >= original.idat.len() {
            return Ok(Encoded::kept(mime, "notSmaller"));
        }
        out = [original.before_idat, new.idat, original.after_idat].concat();
    }
    if out.len() >= raw.len() {
        return Ok(Encoded::kept(mime, "notSmaller"));
    }
    Ok(Encoded {
        mime: target,
        bytes: Some(Arc::from(out)),
        reason: if resized {
            "resized"
        } else if target == "image/jpeg" {
            "lossy"
        } else {
            "lossless"
        },
    })
}
