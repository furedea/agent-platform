//! Newline-delimited JSON on a byte stream: one request line in, one response line out.

use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Reads one request line of at most `max_bytes` bytes, without its newline.
///
/// The reader stops after `max_bytes` plus one, so a client cannot make the Gateway buffer more
/// than that. A request that is too long comes back as long as it was read, for the core to
/// refuse by its length.
pub(crate) async fn read_request_line<R>(reader: R, max_bytes: usize) -> std::io::Result<Vec<u8>>
where
    R: AsyncBufRead + Unpin,
{
    let limit = u64::try_from(max_bytes)
        .unwrap_or(u64::MAX)
        .saturating_add(2);
    let mut line = Vec::new();
    reader.take(limit).read_until(b'\n', &mut line).await?;
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    Ok(line)
}

/// Writes one response line.
pub(crate) async fn write_response_line<W>(mut writer: W, response: &[u8]) -> std::io::Result<()>
where
    W: AsyncWrite + Unpin,
{
    writer.write_all(response).await?;
    writer.write_all(b"\n").await?;
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use tokio::io::BufReader;

    use super::*;
    use crate::test_support::block_on;

    fn line(data: &'static [u8], max_bytes: usize) -> Vec<u8> {
        block_on(read_request_line(BufReader::new(data), max_bytes)).unwrap()
    }

    #[test]
    fn a_line_is_returned_without_its_newline() {
        assert_eq!(line(b"{\"a\":1}\nnext", 100), b"{\"a\":1}");
    }

    #[test]
    fn a_line_of_exactly_the_limit_is_returned_whole() {
        assert_eq!(line(b"12345\n", 5), b"12345");
    }

    #[test]
    fn a_longer_line_comes_back_longer_than_the_limit_and_not_whole() {
        let read = line(&[b'x'; 1000], 5);

        assert!(read.len() > 5 && read.len() < 1000);
    }

    #[test]
    fn an_empty_stream_gives_an_empty_line() {
        assert!(line(b"", 5).is_empty());
    }
}
