use std::{error::Error, io::ErrorKind};

use axum::{
    body::{Body, Bytes},
    http::StatusCode,
};
use futures_util::StreamExt;

#[derive(Debug)]
pub(super) struct ReadFailure {
    pub(super) received: usize,
    pub(super) status: StatusCode,
    pub(super) code: &'static str,
    pub(super) message: &'static str,
}

impl ReadFailure {
    fn from_stream(received: usize, error: &axum::Error) -> Self {
        let mut cause = error.source();
        while let Some(err) = cause {
            if err
                .downcast_ref::<hyper::Error>()
                .is_some_and(|e| e.is_incomplete_message() || e.is_closed() || e.is_canceled())
                || err.downcast_ref::<std::io::Error>().is_some_and(|e| {
                    matches!(
                        e.kind(),
                        ErrorKind::UnexpectedEof
                            | ErrorKind::ConnectionAborted
                            | ErrorKind::ConnectionReset
                            | ErrorKind::BrokenPipe
                    )
                })
            {
                return Self {
                    received,
                    status: StatusCode::from_u16(499).unwrap_or(StatusCode::BAD_REQUEST),
                    code: "request_body_interrupted",
                    message: "客户端在请求发送完成前断开了连接。",
                };
            }
            cause = err.source();
        }
        Self {
            received,
            status: StatusCode::BAD_REQUEST,
            code: "request_body_read_failed",
            message: "Turbo 未能完整读取本地请求。",
        }
    }
}

// 按实际到达的分块分配内存，不依据 Content-Length 预分配。Hybrid HTTP 已有完整
// 的单块正文，直接交给压缩流程，避免为大图历史再复制一份。
pub(super) async fn read(body: Body) -> Result<Bytes, ReadFailure> {
    let mut stream = body.into_data_stream();
    let mut first = None;
    let mut data = Vec::new();
    let mut received: usize = 0;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|err| ReadFailure::from_stream(received, &err))?;
        if chunk.is_empty() {
            continue;
        }
        if received == 0 {
            received = chunk.len();
            first = Some(chunk);
            continue;
        }
        received = received.saturating_add(chunk.len());
        data.try_reserve(received - data.len())
            .map_err(|_| ReadFailure {
                received,
                status: StatusCode::INTERNAL_SERVER_ERROR,
                code: "request_body_allocation_failed",
                message: "本机可用内存不足，Turbo 无法继续接收请求。",
            })?;
        if let Some(head) = first.take() {
            data.extend_from_slice(&head);
        }
        data.extend_from_slice(&chunk);
    }
    Ok(first.unwrap_or_else(|| Bytes::from(data)))
}
