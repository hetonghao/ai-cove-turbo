use std::{error::Error, io, time::Duration};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use minisign_verify::{PublicKey, Signature};
use updater_http::{
    Client, Response, StatusCode, Url,
    header::{
        ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, CONTENT_RANGE, ETAG, HeaderValue, IF_RANGE,
        RANGE,
    },
};

#[cfg(test)]
mod tests;

const MAX_BYTES: u64 = 128 * 1024 * 1024;
const RETRY_DELAYS_MS: [u64; 4] = [300, 600, 1_200, 2_400];

pub(super) async fn download_verified(
    url: &Url,
    signature: &str,
    public_key: &str,
    mut progress: impl FnMut(u8, &str),
) -> Result<Vec<u8>, String> {
    let key = PublicKey::decode(&decode_text(public_key)?).map_err(|_| "更新公钥无效")?;
    let signature = Signature::decode(&decode_text(signature)?).map_err(|_| "更新签名无效")?;
    let builder = Client::builder()
        .user_agent(concat!("ai-cove-turbo/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(Duration::from_secs(30));
    let client = if matches!(url.host_str(), Some("127.0.0.1" | "[::1]" | "localhost")) {
        builder.no_proxy()
    } else {
        builder.https_only(true)
    }
    .build()
    .map_err(|_| "无法初始化下载连接")?;

    let mut download = Download::default();
    let mut delays = RETRY_DELAYS_MS.into_iter();
    loop {
        match download.receive(&client, url, &mut progress).await {
            Ok(()) => break,
            Err(Failure::Stop(reason)) => return Err(reason),
            Err(Failure::Retry(reason)) => {
                let Some(delay) = delays.next() else {
                    let position = if download.total.is_some() && !download.bytes.is_empty() {
                        format!("（{}%）", download.percent())
                    } else {
                        String::new()
                    };
                    return Err(format!("{reason}{position}，可从官网下载"));
                };
                let message = if download.resume_info().is_some() {
                    "连接中断，正在续传更新"
                } else {
                    "正在重新连接更新服务器"
                };
                progress(download.percent(), message);
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
        }
    }

    // Update::install 不会再次验签。与 Tauri 的 Update::download 一样，对完整文件验签后才交给调用方。
    key.verify(&download.bytes, &signature, true)
        .map_err(|_| "更新包签名验证失败，已取消安装")?;
    Ok(download.bytes)
}

fn decode_text(encoded: &str) -> Result<String, &'static str> {
    let bytes = STANDARD.decode(encoded).map_err(|_| "更新签名格式无效")?;
    String::from_utf8(bytes).map_err(|_| "更新签名格式无效")
}

enum Failure {
    Retry(String),
    Stop(String),
}

fn interruption(error: &updater_http::Error) -> &'static str {
    if error.is_timeout() {
        return "接收更新包超时";
    }
    // reqwest 将多种响应流错误都显示为 error decoding response body。
    let mut source = error.source();
    while let Some(cause) = source {
        if let Some(err) = cause.downcast_ref::<io::Error>() {
            match err.kind() {
                io::ErrorKind::UnexpectedEof => return "连接提前关闭",
                io::ErrorKind::ConnectionReset => return "连接被重置",
                io::ErrorKind::ConnectionAborted => return "连接被中止",
                io::ErrorKind::TimedOut => return "接收更新包超时",
                _ => {}
            }
        }
        source = cause.source();
    }
    "下载连接中断"
}

#[derive(Default)]
struct Download {
    bytes: Vec<u8>,
    total: Option<u64>,
    etag: Option<HeaderValue>,
}

impl Download {
    fn resume_info(&self) -> Option<(&HeaderValue, u64)> {
        let total = self.total?;
        let offset = self.bytes.len() as u64;
        (0 < offset && offset < total).then_some((self.etag.as_ref()?, total))
    }

    fn percent(&self) -> u8 {
        self.total
            .and_then(|size| (self.bytes.len() as u64 * 100).checked_div(size))
            .map_or(0, |pct| pct.min(99) as u8)
    }

    async fn receive(
        &mut self,
        client: &Client,
        url: &Url,
        progress: &mut impl FnMut(u8, &str),
    ) -> Result<(), Failure> {
        let mut request = client
            .get(url.clone())
            .header(ACCEPT, "application/octet-stream")
            .header(ACCEPT_ENCODING, "identity");
        if let Some((etag, _)) = self.resume_info() {
            request = request
                .header(RANGE, format!("bytes={}-", self.bytes.len()))
                .header(IF_RANGE, etag);
        }
        let mut response = request.send().await.map_err(|err| {
            if err.is_connect() || err.is_timeout() || err.is_request() {
                Failure::Retry("无法连接更新服务器".into())
            } else {
                Failure::Stop("更新地址无效".into())
            }
        })?;
        self.accept_response(&response)?;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|err| Failure::Retry(interruption(&err).into()))?
        {
            let size = self.bytes.len() as u64 + chunk.len() as u64;
            if size > self.total.unwrap_or(MAX_BYTES) {
                return Err(Failure::Stop("更新包大小异常".into()));
            }
            self.bytes.extend_from_slice(&chunk);
            progress(self.percent(), "正在下载签名更新");
        }
        if self
            .total
            .is_some_and(|total| total != self.bytes.len() as u64)
        {
            return Err(Failure::Retry("更新包未下载完整".into()));
        }
        Ok(())
    }

    fn accept_response(&mut self, response: &Response) -> Result<(), Failure> {
        let headers = response.headers();
        let status = response.status();
        if status.is_server_error() || status == StatusCode::REQUEST_TIMEOUT {
            return Err(Failure::Retry(format!("更新服务器暂时不可用（{status}）")));
        }
        if headers
            .get(CONTENT_ENCODING)
            .is_some_and(|value| value != "identity")
        {
            return Err(Failure::Stop("更新包编码异常".into()));
        }
        match status {
            StatusCode::OK => {
                // 不支持 Range 或文件已更新时，200 是新的完整响应，不能接到已有数据后。
                *self = Self::default();
                self.total = response.content_length();
                if self.total.is_some_and(|size| size == 0 || size > MAX_BYTES)
                    || headers.contains_key(CONTENT_RANGE)
                {
                    return Err(Failure::Stop("更新包大小异常".into()));
                }
                self.etag = headers
                    .get(ETAG)
                    .filter(|value| {
                        let token = value.as_bytes();
                        token.len() >= 2 && token.starts_with(b"\"") && token.ends_with(b"\"")
                    })
                    .cloned();
            }
            StatusCode::PARTIAL_CONTENT if self.matches_range(response) => {}
            StatusCode::PARTIAL_CONTENT | StatusCode::RANGE_NOT_SATISFIABLE
                if self.resume_info().is_some() =>
            {
                *self = Self::default();
                return Err(Failure::Retry("续传内容不一致".into()));
            }
            _ => return Err(Failure::Stop(format!("更新服务器返回 {status}"))),
        }
        Ok(())
    }

    fn matches_range(&self, response: &Response) -> bool {
        let Some((etag, total)) = self.resume_info() else {
            return false;
        };
        let start = self.bytes.len() as u64;
        let range = format!("bytes {start}-{}/{total}", total - 1);
        // 部分 CDN 节点在 If-Range 不匹配时仍返回 206，必须独立检查响应标识和范围。
        response.headers().get(ETAG) == Some(etag)
            && response
                .headers()
                .get(CONTENT_RANGE)
                .is_some_and(|value| value == range.as_str())
            && response
                .content_length()
                .is_none_or(|length| length == total - start)
    }
}
