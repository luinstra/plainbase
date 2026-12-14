use std::fmt;
use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::time::Duration;

use indexmap::IndexMap;
use plainbase_domain::compat;

#[derive(Clone, PartialEq, Eq)]
pub struct WireResponse {
    pub status: i32,
    pub headers: IndexMap<String, Vec<String>>,
    pub body: String,
}

impl fmt::Debug for WireResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WireResponse")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Bypass client media parsing so the listener sees each field as supplied, including duplicates.
pub fn media_wire_request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[String],
    body: &[u8],
    require_content_length: bool,
) -> io::Result<WireResponse> {
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for field in headers {
        request.push_str(field);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    // The fixture sends an ASCII head and leaves the supplied body bytes alone.
    let request: Vec<u8> = request
        .chars()
        .map(|ch| if ch.is_ascii() { ch as u8 } else { b'?' })
        .collect();
    socket.write_all(&request)?;
    socket.write_all(body)?;
    socket.flush()?;
    read_wire_response(socket, require_content_length)
}

fn read_wire_response(socket: TcpStream, require_content_length: bool) -> io::Result<WireResponse> {
    let mut input = BufReader::new(socket);
    let mut head = Vec::new();
    // Check the bounds before reading so an incomplete response cannot grow the fixture buffer.
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() == 16_384 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "oversized fixture response head",
            ));
        }
        let mut byte = [0];
        if input.read(&mut byte)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "response ended before its head",
            ));
        }
        head.push(byte[0]);
    }

    // Header bytes each become one character. Only the response body is decoded as UTF-8.
    let head: String = head.into_iter().map(char::from).collect();
    let (status_line, fields) = head.split_once("\r\n").unwrap_or((&head, ""));
    let mut headers = IndexMap::<String, Vec<String>>::new();
    for field in fields.split("\r\n").filter(|line| !line.is_empty()) {
        let (name, value) = field.split_once(':').unwrap_or((field, field));
        headers
            .entry(compat::lowercase(name))
            .or_default()
            .push(compat::trim(value).to_owned());
    }
    let length = match headers.get("content-length").map(Vec::as_slice) {
        Some([length]) => compat::to_int_or_null(length)
            .and_then(|length| usize::try_from(length).ok())
            .filter(|length| *length <= 65_536)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected fixture response size",
                )
            })?,
        // Setup also reads 204 responses, which have neither a body nor Content-Length.
        None if !require_content_length => 0,
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "fixture response requires one Content-Length field",
            ));
        }
    };
    let mut body = Vec::with_capacity(length);
    input.take(length as u64).read_to_end(&mut body)?;
    if body.len() != length {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "response ended before its body",
        ));
    }
    let status = status_line
        .split(' ')
        .nth(1)
        .and_then(compat::to_int_or_null)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid fixture response status",
            )
        })?;
    Ok(WireResponse {
        status,
        headers,
        body: compat::decode_to_string(&body),
    })
}
