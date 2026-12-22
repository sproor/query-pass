use std::{future::poll_fn, pin::pin, task::Poll};

pub(super) enum First<A, B> {
    Left(A),
    Right(B),
}

/// Waits for the first of the two and drops the other. If both are ready, the left one wins.
pub(super) async fn race<A, B>(
    left: impl Future<Output = A>,
    right: impl Future<Output = B>,
) -> First<A, B> {
    let (mut left, mut right) = (pin!(left), pin!(right));
    poll_fn(|context| {
        if let Poll::Ready(value) = left.as_mut().poll(context) {
            return Poll::Ready(First::Left(value));
        }
        right.as_mut().poll(context).map(First::Right)
    })
    .await
}
