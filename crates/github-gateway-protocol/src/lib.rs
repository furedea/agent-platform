#![doc = include_str!("../README.md")]

mod account;
mod admin;
mod approval;
mod auto_merge;
mod error_response;
mod git;
mod github;
mod list;
mod optional;
mod request;
mod response;
mod text;

pub use account::{Repository, RepositoryError};
pub use admin::{
    AdminRequest, AdminResponse, ApprovalDecision, ApprovalDetail, ApprovalEntry, ApprovalExecuted,
    ApprovalList, ApprovalSelector, NoParams,
};
pub use approval::{
    ApprovalId, ApprovalIdError, ApprovalPending, ApprovalRecord, ApprovalRecordSchema,
    ApprovalRef, ApprovalState, ApprovalStatusResult, GitPushOutcome, Sha256Digest,
    Sha256DigestError, WorkflowChange, WorkflowChangeKind,
};
pub use auto_merge::{
    AutoMergeBlocked, AutoMergeCategory, AutoMergeDetail, AutoMergeLevel, AutoMergeMerged,
    AutoMergeOutcome, AutoMergePending, AutoMergeReason, PendingState, PrAutoMergeParams,
};
pub use error_response::{
    ErrorCause, ErrorCode, ErrorFieldsError, ErrorResponse, HttpStatus, HttpStatusError,
};
pub use git::{
    AgentBranchName, AgentBranchNameError, BranchName, BranchNameError, Bundle, BundleError,
    ObjectId, ObjectIdError,
};
pub use github::{DatabaseId, IssueNumber, ReviewThreadId};
pub use list::{UniqueList, UniqueListError};
pub use request::{
    CommentEditParams, GitPushParams, IssueChanges, IssueChangesError, IssueChangesFields,
    IssueCreateParams, IssueEditParams, Labels, NoChangesError, NumberedComment, PrChanges,
    PrChangesFields, PrCreateParams, PrEditParams, PrReadParams, PrReadPart, PushLease,
    RepoFetchParams, Request, ReviewThreadRef, ReviewThreadReplyParams, RunLimit, RunLimitError,
    RunListParams, RunRef,
};
pub use response::{
    Check, CommentRef, FetchedBranch, FetchedBranches, FetchedBranchesError, FileStatus,
    GitPushResult, IssueRef, Job, JobLog, PrFile, PrReadResult, PullRequestRef, RepoFetchResult,
    Response, Review, ReviewComment, ReviewState, ReviewThreadResolveResult, Run, RunConclusion,
    RunListResult, RunLogsResult, RunRerunFailedResult, RunStatus, RunViewResult,
};
pub use text::{Body, BoundedText, ErrorMessage, Label, NonEmptyText, TextLengthError, Title};
