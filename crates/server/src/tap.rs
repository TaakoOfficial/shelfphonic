//! Watches a response body as it is sent, without changing its length or its headers.

use std::pin::Pin;
use std::task::{Context, Poll};

use axum::body::{Body, Bytes, HttpBody};
use axum::response::Response;
use http_body::{Frame, SizeHint};

pub enum Seen {
    /// More is about to be asked for. An error returned here ends the response with it.
    Asking,
    Sent(usize),
    /// The body failed part way.
    Broke,
}

struct Tap<F> {
    inner: Body,
    watch: F,
    over: bool,
}

impl<F: FnMut(Seen) -> Option<std::io::Error> + Unpin> HttpBody for Tap<F> {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let tap = self.get_mut();
        // Compression may ask again after an error.
        if tap.over {
            return Poll::Ready(None);
        }
        if let Some(cut) = (tap.watch)(Seen::Asking) {
            tap.over = true;
            return Poll::Ready(Some(Err(axum::Error::new(cut))));
        }
        let next = Pin::new(&mut tap.inner).poll_frame(context);
        match &next {
            Poll::Ready(Some(Ok(frame))) => {
                if let Some(data) = frame.data_ref() {
                    (tap.watch)(Seen::Sent(data.len()));
                }
            }
            Poll::Ready(Some(Err(_))) => {
                tap.over = true;
                (tap.watch)(Seen::Broke);
            }
            Poll::Ready(None) | Poll::Pending => {}
        }
        next
    }

    fn is_end_stream(&self) -> bool {
        self.over || self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

pub fn watch<F>(response: Response, watch: F) -> Response
where
    F: FnMut(Seen) -> Option<std::io::Error> + Send + Unpin + 'static,
{
    response.map(|inner| Body::new(Tap { inner, watch, over: false }))
}
