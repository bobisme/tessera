use std::{collections::VecDeque, num::NonZeroUsize};

/// The queue owns committed messages. A failed offer transfers the original
/// value back to the caller. A receiver takes sole ownership on dequeue.
pub(crate) struct Fifo<T> {
    queue: VecDeque<T>,
    capacity: NonZeroUsize,
    send_open: bool,
    receive_open: bool,
    closed_by_stop: bool,
    was_full: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Send<T> {
    Committed,
    Full(T),
    Closed(T),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Receive<T> {
    Value(T),
    Empty,
    End,
}

impl<T> Fifo<T> {
    pub(crate) fn new(capacity: NonZeroUsize) -> Self {
        Self {
            queue: VecDeque::new(),
            capacity,
            send_open: true,
            receive_open: true,
            closed_by_stop: false,
            was_full: false,
        }
    }

    pub(crate) fn send_ready(&self) -> bool {
        !self.send_open || !self.receive_open || self.queue.len() < self.capacity.get()
    }

    pub(crate) fn receive_ready(&self) -> bool {
        !self.send_open || !self.receive_open || !self.queue.is_empty()
    }

    pub(crate) fn pending(&self) -> bool {
        !self.queue.is_empty()
    }

    pub(crate) fn send(&mut self, value: T) -> Send<T> {
        if !self.send_open || !self.receive_open {
            return Send::Closed(value);
        }
        if !self.send_ready() {
            return Send::Full(value);
        }
        self.queue.push_back(value);
        Send::Committed
    }

    pub(crate) fn receive(&mut self) -> Receive<T> {
        match self.queue.pop_front() {
            Some(value) => Receive::Value(value),
            None if self.receive_ready() => Receive::End,
            None => Receive::Empty,
        }
    }

    /// Call this before closing a side. `stopped` says that the program was
    /// asked to stop, and that this cancelled the task that closes it.
    pub(crate) fn closing(&mut self, stopped: bool) {
        if self.send_open && self.receive_open {
            self.closed_by_stop = stopped;
            self.was_full = !self.send_ready();
        }
    }

    /// Whether the queue would still be open if nobody had asked the program
    /// to stop. Its end is then no result.
    pub(crate) fn closed_by_stop(&self) -> bool {
        self.closed_by_stop
    }

    /// Whether a sender would have to wait if the queue had stayed open.
    pub(crate) fn was_full(&self) -> bool {
        self.was_full
    }

    pub(crate) fn close_send(&mut self) {
        self.send_open = false;
    }

    pub(crate) fn close_receive(&mut self) -> impl Iterator<Item = T> + '_ {
        self.receive_open = false;
        self.queue.drain(..)
    }
}

#[cfg(test)]
mod tests {
    use super::{Fifo, Receive, Send};
    use std::{cell::RefCell, num::NonZeroUsize};

    #[derive(Debug)]
    struct Owned<'a>(&'static str, &'a RefCell<Vec<&'static str>>);

    impl Drop for Owned<'_> {
        fn drop(&mut self) {
            self.1.borrow_mut().push(self.0);
        }
    }

    #[test]
    fn closing_receiver_releases_committed_value_and_returns_uncommitted_value() {
        let released = RefCell::new(vec![]);
        let mut fifo = Fifo::new(NonZeroUsize::MIN);
        assert!(matches!(fifo.send(Owned("A", &released)), Send::Committed));
        let Send::Full(b) = fifo.send(Owned("B", &released)) else {
            panic!("B must remain with the sender");
        };
        assert!(released.borrow().is_empty());
        drop(fifo.close_receive());
        assert_eq!(*released.borrow(), ["A"]);
        let Send::Closed(b) = fifo.send(b) else {
            panic!("receiver closed before B could commit");
        };
        assert!(matches!(fifo.receive(), Receive::End));
        drop(fifo);
        assert_eq!(*released.borrow(), ["A"]);
        drop(b);
        assert_eq!(*released.borrow(), ["A", "B"]);
    }
}
