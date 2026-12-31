//! Job domain: snapshots, batches, requests, the FIFO queue and its workers.

mod queue;
mod request;
mod types;

pub use queue::{execution_lane_for, JobQueue, QueueConfig};
pub use request::{JobRequest, SubmitRequest, SubmitResult};
pub(crate) use types::timestamp_to_db;
pub use types::{
    BatchKind, BatchSnapshot, BatchState, ExecutionLane, InterruptReason, JobAction, JobError,
    JobProgress, JobRecord, JobSnapshot, JobState,
};
