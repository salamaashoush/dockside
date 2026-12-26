//! Everything Dockside knows about container engines and clusters, with no
//! dependency on the user interface or the application's settings.
//!
//! Callers say what to act on: a Docker client is built for a runtime, a
//! Kubernetes client for a [`kubernetes::ClusterSession`].

pub mod colima;
pub mod docker;
pub mod files;
pub mod kubernetes;
pub mod logs;
pub mod models;
pub mod platform;
pub mod process;
pub mod processes;
pub mod time;
pub mod yaml;
