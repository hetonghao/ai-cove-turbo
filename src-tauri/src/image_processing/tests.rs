use super::*;
use image::{
    ImageEncoder as _,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use serde_json::json;
const EXIF: &[u8] = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";

#[test]
fn image_preferences_default_only_missing_fields() -> Result<(), serde_json::Error> {
    let defaults: Settings = serde_json::from_value(json!({}))?;
    assert_eq!(defaults.mode, Mode::Lossless);
    assert_eq!((defaults.max_side, defaults.quality), (1536, 75));
    let saved: Settings =
        serde_json::from_value(json!({"mode":"lossy","maxSide":2048,"quality":85}))?;
    assert_eq!(saved.mode, Mode::Lossy);
    assert_eq!((saved.max_side, saved.quality), (2048, 85));
    Ok(())
}

fn fixture() -> Result<Bytes, Box<dyn std::error::Error>> {
    let mut png = Vec::new();
    let pixels: Vec<u8> = (0..256u32 * 128)
        .flat_map(|i| [u8::try_from((i / 256) % 3 * 92).unwrap_or(0), 77, 133])
        .collect();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::NoFilter)
        .write_image(&pixels, 256, 128, image::ExtendedColorType::Rgb8)?;
    let url = format!("data:image/png;base64,{}", STANDARD.encode(&png));
    Ok(Bytes::from(serde_json::to_vec(
        &json!({"input":[{"role":"user","content":[{"type":"input_image","image_url":url,"detail":"high"}]},{"type":"function_call_output","call_id":"call1","output":[{"type":"input_image","image_url":url}]}]}),
    )?))
}
#[tokio::test(start_paused = true)]
async fn image_batch_waits_for_capacity_and_compresses_all_cold_and_repeated_images()
-> Result<(), Box<dyn std::error::Error>> {
    let processor = Arc::new(Processor::default());
    processor.configure(Settings {
        mode: Mode::Lossy,
        quality: 4,
        ..Settings::default()
    });
    let mut parts = Vec::new();
    for color in 0..122u8 {
        let mut png = Vec::new();
        PngEncoder::new_with_quality(
            &mut png,
            CompressionType::Uncompressed,
            FilterType::NoFilter,
        )
        .write_image(
            &[color; 32 * 32 * 3],
            32,
            32,
            image::ExtendedColorType::Rgb8,
        )?;
        parts.push(json!({"type":"input_image","image_url":format!("data:image/png;base64,{}", STANDARD.encode(png))}));
    }
    let parts: Vec<_> = parts.iter().cycle().take(257).collect();
    let body = Bytes::from(serde_json::to_vec(
        &json!({"input":[{"role":"user","content":parts}]}),
    )?);
    let permit = processor.hold_encoders_for_test().await?;
    let task = processor.prepare(body, "a".into(), true);
    tokio::pin!(task);
    tokio::select! {
        biased;
        _ = &mut task => return Err("compression bypassed the busy workers".into()),
        () = tokio::time::sleep(Duration::from_secs(15)) => {}
    }
    drop(permit);
    let (_, report) = task.await?;
    let report = report.ok_or("missing report")?;
    assert_eq!((report.count, report.hits), (257, 135));
    assert_eq!(report.marker().as_deref(), Some("v1/changed/257"));
    assert_eq!(report.details.len(), report.count);
    assert!(
        report
            .details
            .iter()
            .all(|item| item.quality == Some(4) && item.to == "image/webp")
    );
    Ok(())
}

#[tokio::test]
async fn image_larger_than_twenty_mib_is_resized_with_the_configured_quality()
-> Result<(), Box<dyn std::error::Error>> {
    let processor = Arc::new(Processor::default());
    processor.configure(Settings {
        mode: Mode::Lossy,
        max_side: 256,
        quality: 42,
        ..Settings::default()
    });
    let mut png = Vec::new();
    PngEncoder::new_with_quality(
        &mut png,
        CompressionType::Uncompressed,
        FilterType::NoFilter,
    )
    .write_image(
        &vec![82; 2800 * 2500 * 3],
        2800,
        2500,
        image::ExtendedColorType::Rgb8,
    )?;
    assert!(png.len() > 20 * 1024 * 1024);
    let url = format!("data:image/png;base64,{}", STANDARD.encode(png));
    let body = Bytes::from(serde_json::to_vec(
        &json!({"input":[{"content":[{"type":"input_image","image_url":url}]}]}),
    )?);
    let (sent, report) = processor.prepare(body, "a".into(), true).await?;
    let report = report.ok_or("missing report")?;
    let detail = report.details.first().ok_or("missing detail")?;
    assert_eq!(detail.quality, Some(42));
    assert_eq!(detail.reason, "resized");
    assert!(sent.len() < 10_000);
    Ok(())
}

#[tokio::test]
async fn client_images_reuse_results_and_reject_invalid_data_without_caching_errors()
-> Result<(), Box<dyn std::error::Error>> {
    let processor = Arc::new(Processor::default());
    let raw = fixture()?;
    let (a, first) = processor.prepare(raw.clone(), "a".into(), true).await?;
    let first = first.ok_or("missing report")?;
    assert_eq!(first.marker().as_deref(), Some("v1/changed/2"));
    assert_eq!(first.hits, 1);
    assert!(a.len() < raw.len());
    let obj: Value = serde_json::from_slice(&a)?;
    assert_eq!(
        obj.pointer("/input/0/content/0/detail"),
        Some(&json!("high"))
    );
    let output = obj
        .pointer("/input/0/content/0/image_url")
        .and_then(Value::as_str)
        .ok_or("missing image")?;
    let (_, encoded) = output.split_once(',').ok_or("invalid data URL")?;
    let decoded = image::load_from_memory(&STANDARD.decode(encoded)?)?.to_rgb8();
    assert_eq!(decoded.get_pixel(0, 2).0, [184, 77, 133]);
    let escaped = std::str::from_utf8(&raw)?.replace("data:", r"\u0064\u0061\u0074\u0061\u003a");
    let (b, warm) = processor
        .prepare(Bytes::from(escaped), "a".into(), true)
        .await?;
    assert!(a == b, "JSON escaping changed the processed output");
    assert_eq!(warm.ok_or("missing warm")?.hits, 2);
    let (_, isolated) = processor.prepare(raw.clone(), "b".into(), true).await?;
    assert_eq!(isolated.ok_or("missing isolated")?.hits, 1);
    processor.configure(Settings {
        min_bytes: 20_480_000,
        ..Settings::default()
    });
    let (same, kept) = processor.prepare(raw.clone(), "a".into(), true).await?;
    assert_eq!(raw, same);
    assert_eq!(
        kept.ok_or("missing kept")?.marker().as_deref(),
        Some("v1/kept")
    );
    processor.configure(Settings::default());
    let mut broken: Value = serde_json::from_slice(&raw)?;
    broken["input"][1]["output"][0]["image_url"] = json!("data:image/png;base64,??");
    let bad = Bytes::from(serde_json::to_vec(&broken)?);
    let before = processor.usage();
    for _ in 0..2 {
        let error = processor
            .prepare(bad.clone(), "a".into(), true)
            .await
            .unwrap_err();
        assert_eq!(error, "第 2 张附图的 Base64 数据无效");
    }
    assert_eq!(processor.usage(), before);
    let lossy = Settings {
        mode: Mode::Lossy,
        format: Format::Png,
        max_side: 32,
        min_bytes: 0,
        ..Settings::default()
    };
    // Input stays below the high threshold and fits the larger max side. Changing only the threshold must invalidate a cached keep.
    processor.configure(Settings {
        mode: Mode::Lossy,
        min_bytes: 20_480_000,
        max_side: 2048,
        ..Settings::default()
    });
    let (_, high) = processor.prepare(raw.clone(), "c".into(), true).await?;
    assert_eq!(high.ok_or("missing high")?.changed, 0);
    processor.configure(Settings {
        mode: Mode::Lossy,
        min_bytes: 0,
        max_side: 2048,
        ..Settings::default()
    });
    let (_, low) = processor.prepare(raw.clone(), "c".into(), true).await?;
    let low = low.ok_or("missing low")?;
    assert_ne!(
        low.details.first().ok_or("missing detail")?.reason,
        "threshold"
    );
    assert_eq!(low.hits, 1);
    processor.configure(lossy);
    let (_, scaled) = processor.prepare(raw.clone(), "c".into(), true).await?;
    assert_eq!(scaled.ok_or("missing resized")?.changed, 2);
    processor.configure(Settings {
        format: Format::Jpeg,
        quality: 60,
        ..lossy
    });
    let (_, jpeg) = processor.prepare(raw.clone(), "c".into(), true).await?;
    let jpeg = jpeg.ok_or("missing jpeg")?;
    assert_eq!(jpeg.changed, 2);
    assert_eq!(jpeg.hits, 1);
    assert!(jpeg.details.iter().all(|item| item.quality == Some(60)));
    processor.clear();
    assert_eq!(processor.usage(), (0, 0));
    Ok(())
}

fn jpeg_request(raw: &[u8]) -> Bytes {
    let url = format!("data:image/jpeg;base64,{}", STANDARD.encode(raw));
    Bytes::from(json!({"input":[{"role":"user","content":[{"type":"input_image","image_url":url,"detail":"original"}]}]}).to_string())
}

fn jpeg_pixels(width: u32, height: u32) -> image::RgbImage {
    image::RgbImage::from_fn(width, height, |x, y| {
        image::Rgb([(x * y).to_le_bytes()[0], (x * 17 + y).to_le_bytes()[0], 89])
    })
}

#[tokio::test]
async fn jpeg_with_unpreservable_metadata_keeps_the_original()
-> Result<(), Box<dyn std::error::Error>> {
    let processor = Arc::new(Processor::default());
    processor.configure(Settings {
        mode: Mode::Lossy,
        ..Settings::default()
    });
    for (segment, payload) in [
        (2, b"ICC_PROFILE\0\x01\x02partial".as_slice()),
        (
            1,
            b"http://ns.adobe.com/xap/1.0/\0<rdf:Description tiff:Orientation='6'/>".as_slice(),
        ),
    ] {
        let mut raw = Vec::new();
        let mut encoder = jpeg_encoder::Encoder::new(&mut raw, 98);
        encoder.add_app_segment(segment, payload.to_vec())?;
        encoder.encode(&jpeg_pixels(128, 64), 128, 64, jpeg_encoder::ColorType::Rgb)?;
        let body = jpeg_request(&raw);
        let (sent, report) = processor.prepare(body.clone(), "a".into(), false).await?;
        assert_eq!(
            report.ok_or("missing report")?.marker().as_deref(),
            Some("v1/kept")
        );
        assert!(sent == body);
    }
    Ok(())
}

#[tokio::test]
async fn long_jpeg_is_resized_instead_of_cancelling_the_attachment_batch()
-> Result<(), Box<dyn std::error::Error>> {
    let pixels = image::RgbImage::from_pixel(32, 16_400, image::Rgb([33, 22, 11]));
    let mut raw = Vec::new();
    image::codecs::jpeg::JpegEncoder::new(&mut raw).encode_image(&pixels)?;
    let processor = Arc::new(Processor::default());
    processor.configure(Settings {
        mode: Mode::Lossy,
        ..Settings::default()
    });
    let (_, report) = processor
        .prepare(jpeg_request(&raw), "a".into(), false)
        .await?;
    assert_eq!(
        report.ok_or("missing report")?.marker().as_deref(),
        Some("v1/changed/1")
    );
    Ok(())
}

#[tokio::test]
async fn lossy_jpeg_respects_source_chroma_sampling_and_original_detail()
-> Result<(), Box<dyn std::error::Error>> {
    use jpeg_encoder::{
        ColorType, Encoder,
        SamplingFactor::{R_4_2_0, R_4_2_2, R_4_4_0, R_4_4_4},
    };
    use zune_jpeg::{JpegDecoder, SampleRatios, zune_core::bytestream::ZCursor};

    let processor = Arc::new(Processor::default());
    processor.configure(Settings {
        mode: Mode::Lossy,
        quality: 75,
        ..Settings::default()
    });
    let pixels = jpeg_pixels(321, 183);
    for (sampling, expected, color, doubled) in [
        (R_4_4_4, SampleRatios::None, ColorType::Rgb, false),
        (R_4_2_0, SampleRatios::HV, ColorType::Rgb, false),
        (R_4_2_2, SampleRatios::H, ColorType::Rgb, false),
        (R_4_4_0, SampleRatios::V, ColorType::Rgb, false),
        (R_4_4_0, SampleRatios::V, ColorType::Rgb, true),
        (R_4_4_4, SampleRatios::None, ColorType::Luma, false),
    ] {
        let mut raw = Vec::new();
        let mut encoder = Encoder::new(&mut raw, 98);
        encoder.set_sampling_factor(sampling);
        encoder.set_progressive(doubled);
        if color == ColorType::Luma {
            encoder.encode(&image::imageops::grayscale(&pixels), 321, 183, color)?;
        } else {
            encoder.encode(&pixels, 321, 183, color)?;
        }
        if doubled {
            // Non-interleaved scans allow equivalent 4:4:0 factors Y=2x2, Cb=Cr=2x1.
            let sof = memchr::memmem::find(&raw, &[0xff, 0xc2]).ok_or("missing SOF2")?;
            for offset in [11, 14, 17] {
                *raw.get_mut(sof + offset).ok_or("missing component")? += 0x10;
            }
        }
        let (sent, report) = processor
            .prepare(jpeg_request(&raw), "a".into(), false)
            .await?;
        assert_eq!(report.ok_or("missing report")?.changed, 1);
        let sent: Value = serde_json::from_slice(&sent)?;
        let part = &sent["input"][0]["content"][0];
        assert_eq!(part["detail"], "original");
        let data = part["image_url"]
            .as_str()
            .and_then(|s| s.strip_prefix("data:image/jpeg;base64,"))
            .ok_or("missing JPEG")?;
        let jpeg = STANDARD.decode(data)?;
        assert!(jpeg.len() < raw.len());
        let mut decoder = JpegDecoder::new(ZCursor::new(&jpeg));
        decoder.decode_headers()?;
        let header = decoder.info().ok_or("missing header")?;
        assert_eq!(header.sample_ratio, expected);
        assert_eq!(
            header.components,
            if color == ColorType::Luma { 1 } else { 3 }
        );
        assert_eq!(
            image::load_from_memory(&jpeg)?.to_rgb8().dimensions(),
            pixels.dimensions()
        );
    }
    Ok(())
}

#[tokio::test]
async fn lossy_jpeg_keeps_metadata_and_reuses_the_first_encoding_in_history()
-> Result<(), Box<dyn std::error::Error>> {
    use image::{ImageDecoder as _, ImageReader, codecs::jpeg::JpegEncoder};
    let pixels = jpeg_pixels(256, 128);
    let mut raw = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut raw, 98);
    let icc = b"test RGB profile";
    encoder.set_icc_profile(icc.to_vec())?;
    encoder.set_exif_metadata(EXIF.to_vec())?;
    encoder.encode_image(&pixels)?;
    let url = format!("data:image/jpeg;base64,{}", STANDARD.encode(&raw));
    let item = json!({"type":"function_call_output", "output":[{"type":"input_image", "image_url":url, "detail":"high"}]});
    let body = Bytes::from(serde_json::to_vec(&json!({"input":[item]}))?);
    let processor = Arc::new(Processor::default());
    let (unchanged, _) = processor.prepare(body.clone(), "a".into(), true).await?;
    assert_eq!(unchanged, body);
    let settings = Settings {
        mode: Mode::Lossy,
        format: Format::Jpeg,
        quality: 70,
        ..Settings::default()
    };
    processor.configure(settings);
    let (first, report) = processor.prepare(body.clone(), "a".into(), true).await?;
    let report = report.ok_or("missing report")?;
    assert_eq!((report.changed, report.hits), (1, 0));
    assert_eq!(
        report.details.first().ok_or("missing detail")?.quality,
        Some(70)
    );
    assert!(report.after < report.before);
    let first: Value = serde_json::from_slice(&first)?;
    let history = json!({"input":[item, {"role":"user","content":"continue"}]});
    let (next, warm) = processor
        .prepare(Bytes::from(serde_json::to_vec(&history)?), "a".into(), true)
        .await?;
    assert_eq!(warm.ok_or("missing report")?.hits, 1);
    let next: Value = serde_json::from_slice(&next)?;
    assert_eq!(first["input"][0], next["input"][0]);
    processor.configure(Settings {
        format: Format::Auto,
        ..settings
    });
    let (legacy, _) = processor.prepare(body.clone(), "a".into(), false).await?;
    assert_eq!(serde_json::from_slice::<Value>(&legacy)?, first);
    let (webp, report) = processor.prepare(body.clone(), "a".into(), true).await?;
    let report = report.ok_or("missing WebP report")?;
    assert_eq!((report.changed, report.hits), (1, 0));
    assert_eq!(
        report.details.first().ok_or("missing detail")?.quality,
        Some(70)
    );
    let (cached, warm) = processor.prepare(body.clone(), "a".into(), true).await?;
    assert_eq!(warm.ok_or("missing WebP cache report")?.hits, 1);
    assert_eq!(cached, webp);
    processor.configure(Settings {
        format: Format::Auto,
        quality: 35,
        ..settings
    });
    let (lower, report) = processor.prepare(body.clone(), "a".into(), true).await?;
    assert_eq!(report.ok_or("missing changed quality report")?.hits, 0);
    assert!(
        lower.len() < webp.len(),
        "WebP must use the selected quality"
    );
    processor.configure(Settings {
        format: Format::Png,
        max_side: 32,
        ..settings
    });
    let (png, _) = processor.prepare(body, "a".into(), true).await?;
    for (sent, prefix) in [
        (first, "data:image/jpeg;base64,"),
        (serde_json::from_slice(&webp)?, "data:image/webp;base64,"),
        (serde_json::from_slice(&png)?, "data:image/png;base64,"),
    ] {
        let data = sent["input"][0]["output"][0]["image_url"]
            .as_str()
            .and_then(|s| s.strip_prefix(prefix))
            .ok_or("unexpected output format")?;
        let bytes = STANDARD.decode(data)?;
        let mut decoder = ImageReader::new(std::io::Cursor::new(bytes))
            .with_guessed_format()?
            .into_decoder()?;
        assert_eq!(decoder.icc_profile()?.as_deref(), Some(icc.as_slice()));
        assert_eq!(decoder.exif_metadata()?.as_deref(), Some(EXIF));
    }
    Ok(())
}

#[tokio::test]
async fn oversized_png_decode_fails_locally_with_image_index()
-> Result<(), Box<dyn std::error::Error>> {
    // The 5120 x 5120 RGBA16 header alone requires 200 MiB, before reading pixel data.
    let mut request: Value = serde_json::from_slice(&fixture()?)?;
    request["input"][1]["output"][0]["image_url"] = json!(
        "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAFAAAABQAEAYAAADmpa/FAAAAAElEQVQ1rwYeAAAAAElFTkSuQmCC"
    );
    let body = Bytes::from(serde_json::to_vec(&request)?);
    let processor = Arc::new(Processor::default());
    processor.configure(Settings {
        mode: Mode::Lossy,
        ..Settings::default()
    });
    let error = processor.prepare(body, "a".into(), true).await.unwrap_err();
    assert_eq!(error, "第 2 张附图解码内存超过 192 MiB");
    Ok(())
}

const AUTO_FORMATS: [(bool, &str); 2] = [(true, "image/webp"), (false, "image/jpeg")];

fn decoded_attachment(
    part: &Value,
    mime: &str,
) -> Result<image::DynamicImage, Box<dyn std::error::Error>> {
    let encoded = part["image_url"]
        .as_str()
        .and_then(|s| s.strip_prefix(&format!("data:{mime};base64,")))
        .ok_or("unexpected attachment format")?;
    Ok(image::load_from_memory(&STANDARD.decode(encoded)?)?)
}

#[tokio::test(start_paused = true)]
async fn lossy_png_keeps_orientation_and_history_bytes_after_cache_expiry()
-> Result<(), Box<dyn std::error::Error>> {
    let mut raw = Vec::new();
    let mut encoder = PngEncoder::new_with_quality(
        &mut raw,
        CompressionType::Uncompressed,
        FilterType::NoFilter,
    );
    encoder.set_exif_metadata(EXIF.to_vec())?;
    encoder.write_image(
        &jpeg_pixels(256, 128),
        256,
        128,
        image::ExtendedColorType::Rgb8,
    )?;
    // sRGB, perceptual rendering intent, immediately after IHDR.
    raw.splice(33..33, *b"\0\0\0\x01sRGB\0\xae\xce\x1c\xe9");
    let url = format!("data:image/png;base64,{}", STANDARD.encode(raw));
    let item =
        json!({"role":"user","content":[{"type":"input_image","image_url":url,"detail":"high"}]});
    let body = Bytes::from(json!({"input":[item]}).to_string());
    let history = Bytes::from(
        json!({"input":[item, {"role":"user","content":"continue"}, item]}).to_string(),
    );
    for (webp, mime) in AUTO_FORMATS {
        let processor = Arc::new(Processor::default());
        processor.configure(Settings {
            mode: Mode::Lossy,
            quality: 64,
            max_side: 128,
            cache_ttl_minutes: 1,
            ..Settings::default()
        });
        let (first, report) = processor.prepare(body.clone(), "a".into(), webp).await?;
        let report = report.ok_or("missing PNG report")?;
        assert_eq!(report.changed, 1);
        assert!(report.after < report.before);
        let first: Value = serde_json::from_slice(&first)?;
        let part = &first["input"][0]["content"][0];
        assert_eq!(part["detail"], "high");
        let decoded = decoded_attachment(part, mime)?;
        assert_eq!((decoded.width(), decoded.height()), (64, 128));
        for hits in [2, 1] {
            let (next, report) = processor.prepare(history.clone(), "a".into(), webp).await?;
            assert_eq!(report.ok_or("missing history report")?.hits, hits);
            let next: Value = serde_json::from_slice(&next)?;
            assert_eq!(first["input"][0], next["input"][0]);
            assert_eq!(first["input"][0], next["input"][2]);
            tokio::time::advance(Duration::from_secs(61)).await;
        }
    }
    Ok(())
}

#[tokio::test]
async fn static_webp_with_metadata_respects_lossy_settings()
-> Result<(), Box<dyn std::error::Error>> {
    let raw = webpx::EncoderConfig::new()
        .quality(95.0)
        .exif(EXIF)
        .icc_profile(b"test RGB profile")
        .encode_rgb(&jpeg_pixels(128, 64), 128, 64, webpx::Unstoppable)?;
    let url = format!("data:image/webp;base64,{}", STANDARD.encode(raw));
    let body = Bytes::from(
        json!({"input":[{"role":"user","content":[{"type":"input_image","image_url":url}]}]})
            .to_string(),
    );
    let processor = Arc::new(Processor::default());
    processor.configure(Settings {
        mode: Mode::Lossy,
        max_side: 64,
        ..Settings::default()
    });
    let (sent, report) = processor.prepare(body, "a".into(), true).await?;
    assert_eq!(report.ok_or("missing report")?.changed, 1);
    let sent: Value = serde_json::from_slice(&sent)?;
    let image = decoded_attachment(&sent["input"][0]["content"][0], "image/webp")?;
    assert_eq!((image.width(), image.height()), (32, 64));
    Ok(())
}

#[tokio::test]
async fn auto_keeps_alpha_in_webp_and_blends_on_white_in_jpeg()
-> Result<(), Box<dyn std::error::Error>> {
    let processor = Arc::new(Processor::default());
    processor.configure(Settings {
        mode: Mode::Lossy,
        max_side: 32,
        ..Settings::default()
    });
    // Hidden blue must not bleed into visible red when the image is halved.
    let pixels = image::RgbaImage::from_fn(64, 32, |x, _| {
        image::Rgba(if x % 2 == 0 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 0]
        })
    });
    let mut raw = Vec::new();
    PngEncoder::new_with_quality(
        &mut raw,
        CompressionType::Uncompressed,
        FilterType::NoFilter,
    )
    .write_image(&pixels, 64, 32, image::ExtendedColorType::Rgba8)?;
    let url = format!("data:image/png;base64,{}", STANDARD.encode(&raw));
    let body = Bytes::from(
        json!({"input":[{"role":"user","content":[{"type":"input_image","image_url":url}]}]})
            .to_string(),
    );
    for (webp, mime) in AUTO_FORMATS {
        let (sent, report) = processor.prepare(body.clone(), "a".into(), webp).await?;
        let report = report.ok_or("missing report")?;
        assert!(report.after < report.before);
        let sent_json: Value = serde_json::from_slice(&sent)?;
        let output = decoded_attachment(&sent_json["input"][0]["content"][0], mime)?.into_rgba8();
        let [r, g, b, a] = output.get_pixel(16, 8).0;
        assert!(r > 240, "hidden color bled into the foreground");
        if webp {
            assert!(a.abs_diff(128) <= 1 && g < 10 && b < 10);
        } else {
            assert!(
                g.abs_diff(128) < 10 && b.abs_diff(128) < 10,
                "expected white background"
            );
        }
        let (again, report) = processor.prepare(sent.clone(), "a".into(), webp).await?;
        assert_eq!(report.ok_or("missing report")?.changed, 0);
        assert_eq!(again, sent);
    }
    Ok(())
}

#[tokio::test]
async fn lossless_png_shrinks_a_screenshot_without_losing_its_color_or_orientation()
-> Result<(), Box<dyn std::error::Error>> {
    // Display P3, sRGB transfer, RGB matrix, full range (cICP chunk including its CRC).
    const COLOR: &[u8] = b"\0\0\0\x04cICP\x0c\x0d\0\x01\x6e\x03\xe3\xef";
    let pixels = image::RgbaImage::from_fn(128, 64, |x, y| {
        image::Rgba(if (x / 8 + y / 16) % 2 == 0 {
            [224, 81, 23, 255]
        } else {
            [38, 83, 170, 0]
        })
    });
    let mut raw = Vec::new();
    let mut encoder = PngEncoder::new_with_quality(
        &mut raw,
        CompressionType::Uncompressed,
        FilterType::NoFilter,
    );
    encoder.set_exif_metadata(EXIF.to_vec())?;
    encoder.write_image(pixels.as_raw(), 128, 64, image::ExtendedColorType::Rgba8)?;
    raw.splice(33..33, COLOR.iter().copied()); // Immediately after IHDR.
    let url = format!("data:image/png;base64,{}", STANDARD.encode(&raw));
    let body = Bytes::from(serde_json::to_vec(
        &json!({"input":[{"role":"user","content":[
            {"type":"input_image", "image_url":url}
        ]}]}),
    )?);

    let processor = Arc::new(Processor::default());
    for webp in [false, true] {
        let (out, report) = processor
            .prepare(body.clone(), "scope".into(), webp)
            .await?;
        let report = report.ok_or("missing report")?;
        assert_eq!(report.marker().as_deref(), Some("v1/changed/1"));
        assert!(report.after < raw.len());
        let obj: Value = serde_json::from_slice(&out)?;
        let encoded = obj
            .pointer("/input/0/content/0/image_url")
            .and_then(Value::as_str)
            .and_then(|url| url.strip_prefix("data:image/png;base64,"))
            .ok_or("expected the original PNG format")?;
        let png = STANDARD.decode(encoded)?;
        assert_eq!(png.len(), report.after);
        assert_eq!(image::load_from_memory(&png)?.into_rgba8(), pixels);
        let mut decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(&png))?;
        assert_eq!(
            image::ImageDecoder::exif_metadata(&mut decoder)?.as_deref(),
            Some(EXIF)
        );
        assert!(png.windows(COLOR.len()).any(|chunk| chunk == COLOR));

        let (cached, warm) = processor
            .prepare(body.clone(), "scope".into(), webp)
            .await?;
        assert_eq!(cached, out);
        assert_eq!(warm.ok_or("missing cached report")?.hits, 1);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn image_cache_renews_on_hit_and_releases_each_entry_after_its_idle_timeout()
-> Result<(), Box<dyn std::error::Error>> {
    let processor = Arc::new(Processor::default());
    processor.configure(serde_json::from_value(json!({ "cacheTtlMinutes": 1 }))?);
    let body = fixture()?;
    processor
        .prepare(body.clone(), "renewed".into(), true)
        .await?;
    processor
        .prepare(body.clone(), "untouched".into(), true)
        .await?;
    let (bytes, entries) = processor.usage();
    assert_eq!(entries, 2);
    assert!(bytes > 0);

    tokio::time::advance(Duration::from_secs(45)).await;
    let (_, report) = processor
        .prepare(body.clone(), "renewed".into(), true)
        .await?;
    assert_eq!(report.ok_or("missing cached report")?.hits, 2);
    tokio::time::sleep(Duration::from_secs(16)).await;
    assert_eq!(processor.usage(), (bytes / 2, 1));

    tokio::time::sleep(Duration::from_secs(45)).await;
    assert_eq!(processor.usage(), (0, 0));
    let (_, report) = processor.prepare(body, "renewed".into(), true).await?;
    assert_eq!(report.ok_or("missing cold report")?.hits, 1);
    Ok(())
}

#[test]
fn metadata_only_uses_own_decision_and_never_survives_the_http_fallback()
-> Result<(), Box<dyn std::error::Error>> {
    let raw=br#"{"type":"response.create","client_metadata":{"x-ai-cove-image-processing":"v1/changed/200","other":"kept"}}"#.to_vec();
    let clean = ws_metadata(raw, None);
    let obj: Value = serde_json::from_slice(&clean)?;
    assert_eq!(obj["client_metadata"], json!({"other":"kept"}));
    let tagged: Value = serde_json::from_slice(&ws_metadata(clean, Some("v1/changed/2")))?;
    assert_eq!(tagged["client_metadata"][HEADER], "v1/changed/2");
    Ok(())
}
