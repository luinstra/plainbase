//! Send raw HTTP requests through the desktop wire fixture.

use std::io::{self, BufReader, Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::sync::LazyLock;
use std::time::Duration;

use plainbase_domain::compat;
use regex::bytes::Regex;

const RESPONSE_LIMIT: usize = 16_384;
static CONTENT_LENGTH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?im-u)^Content-Length: ([0-9]+)\r?$").expect("constant Content-Length pattern")
});

/// Sends headers even when the test withholds part of the body. Optional reads are bounded.
pub fn desktop_http(
    port: u16,
    method: &str,
    path: &str,
    headers: Option<&[&str]>,
    body: &[u8],
    read_body: bool,
) -> io::Result<String> {
    let mut socket = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    let host = format!("Host: 127.0.0.1:{port}");
    let defaults = [host.as_str()];
    let headers = headers.unwrap_or(&defaults);
    let mut request = format!("{method} {path} HTTP/1.1\r\n");
    for header in headers {
        request.push_str(header);
        request.push_str("\r\n");
    }
    request.push_str("Connection: close\r\n\r\n");
    socket.write_all(request.as_bytes())?;
    socket.write_all(body)?;
    socket.flush()?;

    let mut input = BufReader::new(socket);
    let mut response = Vec::new();
    while response.len() < RESPONSE_LIMIT {
        let mut byte = [0];
        if input.read(&mut byte)? == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "connection ended before response: {}",
                    compat::decode_to_string(&response)
                ),
            ));
        }
        response.push(byte[0]);
        if response.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if read_body
        || (method == "GET"
            && path == "/healthz"
            && compat::decode_to_string(&response).contains("200 OK"))
    {
        let available = RESPONSE_LIMIT - response.len();
        let remaining = match CONTENT_LENGTH.captures(&response) {
            Some(capture) => compat::decode_to_string(&capture[1])
                .parse::<i32>()
                .map(|length| length as u64)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?,
            None => available as u64,
        };
        if remaining > available as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "response body exceeds test limit",
            ));
        }
        input.take(remaining).read_to_end(&mut response)?;
    }
    Ok(compat::decode_to_string(&response))
}
