//! Reusable owner-side driver. Include alongside `task_plan_v1.rs` as
//! `plan` in the integrating runtime; no application-specific Rust is needed.
#[path = "scheduler_v1.rs"]
mod scheduler;

use super::plan::{Group, Value};
use scheduler::{
    Failure, nc_task_failure_v1, nc_task_free_v1, nc_task_join_v1, nc_task_new_v1,
    nc_task_spawn_v1, nc_task_step_v1,
};
use std::{
    ptr::{NonNull, null, null_mut},
    task::Poll,
};

pub(crate) use scheduler::Kernel;

const OK: u32 = 0;
const PENDING: u32 = 3;
const CANCELLED: u32 = 4;
const FAILED: u32 = 5;
const IDLE: u32 = 6;

#[derive(Debug)]
pub(crate) enum Error {
    InvalidPlan,
    Runtime(u32),
    Child {
        record: Failure,
        paths: Vec<Vec<u64>>,
    },
}

struct Scope {
    handle: NonNull<scheduler::Scheduler>,
    prefix: Vec<u64>,
    tasks: Vec<(u64, u64)>,
}

impl Drop for Scope {
    fn drop(&mut self) {
        // Every step joins its workers before returning to this owner.
        unsafe { nc_task_free_v1(self.handle.as_ptr()) }
    }
}

impl Scope {
    fn new(width: usize, prefix: &[u64]) -> Result<Self, Error> {
        let handle = NonNull::new(nc_task_new_v1(width, 0)).ok_or(Error::InvalidPlan)?;
        Ok(Self {
            handle,
            prefix: prefix.to_vec(),
            tasks: Vec::new(),
        })
    }

    fn spawn(&mut self, kernel: Kernel, pc: u64, ordinal: u64) -> Result<usize, Error> {
        let mut ticket = 0;
        let status = unsafe {
            nc_task_spawn_v1(
                self.handle.as_ptr(),
                Some(kernel),
                pc,
                null(),
                0,
                0,
                &mut ticket,
            )
        };
        if status != OK {
            return Err(Error::Runtime(status));
        }
        let index = self.tasks.len();
        self.tasks.push((ticket, ordinal));
        Ok(index)
    }

    fn ticket(&self, task: usize) -> Result<u64, Error> {
        self.tasks
            .get(task)
            .map(|&(ticket, _)| ticket)
            .ok_or(Error::InvalidPlan)
    }

    fn step(&self) -> Result<bool, Error> {
        match unsafe { nc_task_step_v1(self.handle.as_ptr(), None, null_mut()) } {
            OK => Ok(true),
            IDLE => Ok(false),
            FAILED => {
                let mut record = Failure::default();
                if unsafe { nc_task_failure_v1(self.handle.as_ptr(), 0, &mut record) } != OK {
                    return Err(Error::Runtime(FAILED));
                }
                let mut path = self.prefix.clone();
                let &(_, ordinal) = self
                    .tasks
                    .iter()
                    .find(|&&(ticket, _)| ticket == record.task)
                    .ok_or(Error::InvalidPlan)?;
                path.push(ordinal);
                Err(Error::Child {
                    record,
                    paths: vec![path],
                })
            }
            status => Err(Error::Runtime(status)),
        }
    }

    fn poll_join(&self, task: usize) -> Result<Poll<Option<i64>>, Error> {
        let ticket = self.ticket(task)?;
        let mut value = 0;
        match unsafe { nc_task_join_v1(self.handle.as_ptr(), ticket, &mut value) } {
            OK => Ok(Poll::Ready(Some(value as i64))),
            CANCELLED => Ok(Poll::Ready(None)),
            PENDING => Ok(Poll::Pending),
            status => Err(Error::Runtime(status)),
        }
    }

    fn join(&self, task: usize) -> Result<Option<i64>, Error> {
        loop {
            if let Poll::Ready(value) = self.poll_join(task)? {
                return Ok(value);
            }
            if !self.step()? {
                return Err(Error::Runtime(PENDING));
            }
        }
    }
}

fn kernel(entries: &[Kernel], index: usize) -> Result<Kernel, Error> {
    entries.get(index).copied().ok_or(Error::InvalidPlan)
}

fn group(
    program: &Group,
    entries: &[Kernel],
    literals: &[String],
    input: &[i64],
    path: &mut Vec<u64>,
) -> Result<Value, Error> {
    match program {
        Group::Map { kernel: id, limit } => {
            let kernel = kernel(entries, *id)?;
            if *limit == 0 {
                return Err(Error::InvalidPlan);
            }
            let mut output = Vec::with_capacity(input.len());
            for (i, &item) in input.iter().enumerate() {
                // An item is a few checked operations, which cost far less than
                // starting a thread, so items run in turn on this one.
                let mut scope = Scope::new(1, path)?;
                let child = scope.spawn(kernel, item as u64, i as u64)?;
                scope.step()?;
                let Poll::Ready(Some(value)) = scope.poll_join(child)? else {
                    return Err(Error::InvalidPlan);
                };
                output.push(value);
            }
            Ok(Value::Ints(output))
        }
        Group::Both { literal, other } => {
            let label = {
                let mut scope = Scope::new(1, path)?;
                let child = scope.spawn(kernel(entries, *literal)?, 0, 0)?;
                let word = scope.join(child)?.ok_or(Error::InvalidPlan)?;
                literals
                    .get(word as usize)
                    .ok_or(Error::InvalidPlan)?
                    .clone()
            };
            path.push(1);
            let result = group(other, entries, literals, input, path);
            if let Err(Error::Child { record, mut paths }) = result {
                paths.push(path.clone());
                path.pop();
                return Err(Error::Child { record, paths });
            }
            path.pop();
            Ok(Value::Pair(label, Box::new(result?)))
        }
    }
}

/// Execute an admitted descriptor and machine entries with scheduler-owned
/// frames. The caller must keep the verified machine object linked for the
/// entire call and use its exact entry table and typed, admitted input.
pub(crate) unsafe fn run(
    program: &Group,
    entries: &[Kernel],
    literals: &[String],
    input: &[i64],
) -> Result<Value, Error> {
    group(program, entries, literals, input, &mut vec![])
}
