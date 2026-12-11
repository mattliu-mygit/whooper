//! Whooper's black-box tests, which run bin/whooper on a throwaway config and state folder (common.rs).
//! They build into one test binary because cargo test runs test binaries one after another: in one
//! binary, all of their tests share its threads, one a CPU core, instead of each file's tests waiting
//! for the slowest test of the file before.

mod agent_github;
mod ask;
mod ask_read;
mod backfill;
mod base_changes;
mod caches;
mod carried;
mod check;
mod checkouts;
mod cleanup;
mod closed_prs;
mod code_explain;
mod commands;
mod common;
mod config;
mod connections;
mod details;
mod diffs;
mod examples;
mod explain;
mod fetch;
mod follow_ups;
mod gaps;
mod lines;
mod locks;
mod not_reviewed;
mod parallel;
mod queue_order;
mod queued;
mod rebases;
mod request;
mod rereviews;
mod rerun;
mod retries;
mod review_decision;
mod review_message;
mod reviews;
mod rewrite;
mod rounds;
mod run_now;
mod runs;
mod sessions;
mod settle;
mod since;
mod skills;
mod stacks;
mod stalls;
mod steps;
mod stops;
mod submit;
mod sync;
mod sync_start;
mod thread_replies;
