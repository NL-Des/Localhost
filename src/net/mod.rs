//! Wrappers sûrs autour de libc (seul endroit avec `cgi/` contenant du `unsafe`).

pub mod epoll;
pub mod socket;
