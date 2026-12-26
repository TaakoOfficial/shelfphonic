//! Holds a body from somewhere else to the length that was asked for.

use bytes::Bytes;
use futures::stream::{self, Stream, StreamExt};

use crate::ByteStream;

/// Passes on `length` bytes after the first `skip`, and fails if there are not that many.
/// Whatever comes after them is never read.
pub fn exact<S, E>(body: S, skip: u64, length: u64) -> ByteStream
where
    S: Stream<Item = Result<Bytes, E>> + Send + 'static,
    E: Send + 'static,
{
    stream::unfold(Some((body.boxed(), skip, length)), |state| async move {
        let (mut body, mut skip, left) = state?;
        if left == 0 {
            return None;
        }
        loop {
            let mut piece: Bytes = match body.next().await {
                Some(Ok(piece)) => piece,
                Some(Err(_)) => {
                    return Some((Err(std::io::Error::other("the connection broke off")), None));
                }
                None => {
                    return Some((Err(std::io::Error::other("the file arrived incomplete")), None));
                }
            };
            if skip >= piece.len() as u64 {
                skip -= piece.len() as u64;
                continue;
            }
            let mut piece = piece.split_off(skip as usize);
            piece.truncate(usize::try_from(left).unwrap_or(usize::MAX));
            let left = left - piece.len() as u64;
            return Some((Ok(piece), Some((body, 0, left))));
        }
    })
    // Response compression asks once more after the end, which `unfold` does not survive.
    .fuse()
    .boxed()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(all: &[&'static str]) -> Vec<Result<Bytes, ()>> {
        all.iter().map(|piece| Ok(Bytes::from_static(piece.as_bytes()))).collect()
    }

    async fn read(all: &[&'static str], skip: u64, length: u64) -> std::io::Result<String> {
        let mut found = exact(stream::iter(pieces(all)), skip, length);
        let mut out = Vec::new();
        while let Some(piece) = found.next().await {
            out.extend_from_slice(&piece?);
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    #[tokio::test]
    async fn gives_the_part_asked_for_and_no_more_or_less() {
        assert_eq!(read(&["ab", "cdef", "gh"], 1, 4).await.unwrap(), "bcde");
        assert_eq!(read(&["ab", "cd"], 0, 3).await.unwrap(), "abc");
        assert!(read(&["ab"], 0, 3).await.is_err());
        assert!(read(&["ab"], 4, 1).await.is_err());
        assert_eq!(read(&["ab"], 0, 0).await.unwrap(), "");
    }
}
