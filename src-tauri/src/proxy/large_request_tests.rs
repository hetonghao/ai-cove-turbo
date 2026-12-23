use super::*;
use crate::image_processing::{Mode, Report, Settings};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use image::{
    ImageEncoder as _,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};

const MIB: usize = 1024 * 1024;
const SIDE: u32 = 672;

#[tokio::test]
async fn websocket_accepts_over_128_mib_and_keeps_the_same_session() -> io::Result<()> {
    let server = FixtureServer::start(FixtureConfig {
        private: PrivateBehavior::Persistent,
        delay_http: false,
    })
    .await?;
    let (proxy, metrics) = start_test_proxy(&server).await?;
    let (mut client, _) = connect_local(&proxy).await?;
    send_create_with_size(&mut client, 128 * MIB + 1024).await?;
    assert_eq!(next_event_type(&mut client).await?, "response.completed");
    let first = metrics.snapshot();
    assert_eq!(first.hybrid_large_request_http, 1);
    assert!(first.raw_bytes > 128 * MIB as u64 && first.sent_bytes < first.raw_bytes);
    send_create(&mut client).await?;
    assert_eq!(next_event_type(&mut client).await?, "response.completed");
    let counts = server.fixture.counts().await;
    assert_eq!((counts.http_requests, counts.private_messages), (1, 1));
    drop(client);
    proxy.stop().await;
    server.stop().await;
    Ok(())
}

// 不使用文本填充。每张 PNG 都有独立的像素，避免缓存或 zstd 把整批图折叠为一张。
fn image_history(count: usize) -> Result<String, image::ImageError> {
    let mut pixels = vec![0u8; (SIDE * SIDE * 4) as usize];
    let mut seed = 31u32;
    let mut body =
        String::from(r#"{"model":"deepseek-v4.1-flash","input":[{"role":"user","content":["#);
    for i in 0..count {
        for pixel in pixels.chunks_exact_mut(4) {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            pixel.copy_from_slice(&seed.to_le_bytes());
        }
        let mut png = Vec::new();
        PngEncoder::new_with_quality(
            &mut png,
            CompressionType::Uncompressed,
            FilterType::NoFilter,
        )
        .write_image(&pixels, SIDE, SIDE, image::ExtendedColorType::Rgba8)?;
        if i > 0 {
            body.push(',');
        }
        body.push_str(r#"{"type":"input_image","image_url":"data:image/png;base64,"#);
        body.push_str(&STANDARD.encode(png));
        body.push_str(r#""}"#);
    }
    body.push_str("]}]}");
    Ok(body)
}

#[tokio::test]
#[ignore = "生成并编码 124 张独立图片，验证最终传输至少 60 MiB，按需运行"]
async fn quality_5_delivers_at_least_60_mib_after_zstd() -> Result<(), Box<dyn std::error::Error>> {
    const COUNT: usize = 124;
    let server = FixtureServer::start(FixtureConfig {
        private: PrivateBehavior::Stateful,
        delay_http: false,
    })
    .await?;
    let (proxy, metrics) = start_test_proxy(&server).await?;
    proxy.images.configure(Settings {
        mode: Mode::Lossy,
        quality: 5,
        ..Settings::default()
    });
    let client = reqwest::Client::new();
    let url = format!("{}/responses", proxy.endpoint());
    let first = image_history(COUNT)?;
    let raw = first.len();
    assert!(raw > 128 * MIB);
    for body in [
        first,
        r#"{"model":"deepseek-v4.1-flash","input":"继续"}"#.to_owned(),
    ] {
        let response = client
            .post(&url)
            .header(header::CONTENT_TYPE, "application/json")
            .header("thread-id", "large-history")
            .body(body)
            .send()
            .await?;
        assert_eq!(response.status(), 200);
        assert!(response.text().await?.contains("response.completed"));
    }
    let events = metrics.traffic_snapshot().recent_requests;
    assert_eq!(events.len(), 2);
    let event = serde_json::to_value(events.first().ok_or("missing first event")?)?;
    let report: Report = serde_json::from_value(
        event
            .get("imageCompression")
            .ok_or("missing image report")?
            .clone(),
    )?;
    assert_eq!(
        (report.count, report.changed, report.hits),
        (COUNT, COUNT, 0)
    );
    assert_eq!(report.details.len(), COUNT);
    assert!(
        report
            .details
            .iter()
            .all(|d| d.quality == Some(5) && d.to == "image/webp" && d.after < d.before)
    );
    let mut requests =
        std::mem::take(&mut *server.fixture.state.http_payloads.lock().await).into_iter();
    let wire = requests.next().ok_or("missing compressed request")?;
    let next = requests.next().ok_or("missing follow-up")?;
    assert_eq!(
        serde_json::from_slice::<Value>(&next)?
            .get("input")
            .and_then(Value::as_str),
        Some("继续")
    );
    assert_eq!(requests.len(), 0);
    assert_eq!(
        server
            .fixture
            .state
            .http_encodings
            .lock()
            .await
            .first()
            .and_then(Option::as_deref),
        Some("zstd")
    );
    let decoded = zstd::decode_all(wire.as_slice())?;
    verify_webp_images(&decoded, COUNT)?;
    assert_eq!(event.get("rawBytes"), Some(&Value::from(raw)));
    assert_eq!(event.get("bodyBytes"), Some(&Value::from(decoded.len())));
    assert_eq!(event.get("sentBytes"), Some(&Value::from(wire.len())));
    println!(
        "quality=5 count={COUNT} changed={} raw={raw} images={}->{} after_images={} zstd={} next=200",
        report.changed,
        report.before,
        report.after,
        decoded.len(),
        wire.len()
    );
    assert!(wire.len() >= 60 * MIB && wire.len() < decoded.len() && decoded.len() < raw);
    proxy.stop().await;
    server.stop().await;
    Ok(())
}

fn verify_webp_images(decoded: &[u8], count: usize) -> Result<(), Box<dyn std::error::Error>> {
    let parsed: Value = serde_json::from_slice(decoded)?;
    let parts = parsed
        .pointer("/input/0/content")
        .and_then(Value::as_array)
        .ok_or("missing images")?;
    assert_eq!(parts.len(), count);
    for part in parts {
        let data = part
            .get("image_url")
            .and_then(Value::as_str)
            .and_then(|s| s.strip_prefix("data:image/webp;base64,"))
            .ok_or("missing WebP")?;
        let bytes = STANDARD.decode(data)?;
        assert_eq!(image::guess_format(&bytes)?, image::ImageFormat::WebP);
        let image = image::load_from_memory(&bytes)?;
        assert_eq!((image.width(), image.height()), (SIDE, SIDE));
    }
    Ok(())
}
