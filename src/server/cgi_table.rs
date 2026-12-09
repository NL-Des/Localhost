use std::collections::HashMap;
use std::os::fd::RawFd;

use crate::cgi::{CgiProcess, process};

#[derive(Default)]
pub struct CgiTable {
    /// fd d'un pipe CGI -> fd du client propriétaire.
    pipes: HashMap<RawFd, RawFd>,
    /// fd du client -> script CGI qui calcule sa réponse.
    running: HashMap<RawFd, CgiProcess>,
    /// Scripts tués pas encore récupérés par `waitpid` (évite les zombies).
    orphans: Vec<libc::pid_t>,
}

impl CgiTable {
    pub fn len(&self) -> usize {
        self.running.len()
    }

    pub fn is_empty(&self) -> bool {
        self.running.is_empty()
    }

    pub fn clients(&self) -> Vec<RawFd> {
        self.running.keys().copied().collect()
    }

    pub fn insert(&mut self, client: RawFd, process: CgiProcess) {
        self.running.insert(client, process);
    }

    pub fn get_mut(&mut self, client: RawFd) -> Option<&mut CgiProcess> {
        self.running.get_mut(&client)
    }

    pub fn take(&mut self, client: RawFd) -> Option<CgiProcess> {
        self.running.remove(&client)
    }

    pub fn add_pipe(&mut self, pipe: RawFd, client: RawFd) {
        self.pipes.insert(pipe, client);
    }

    pub fn owner_of(&self, pipe: RawFd) -> Option<RawFd> {
        self.pipes.get(&pipe).copied()
    }

    pub fn forget_pipe(&mut self, pipe: RawFd) {
        self.pipes.remove(&pipe);
    }

    pub fn push_orphan(&mut self, pid: libc::pid_t) {
        self.orphans.push(pid);
    }

    pub fn reap_orphans(&mut self) {
        self.orphans
            .retain(|&pid| process::wait_nohang(pid).is_none());
    }

    pub fn drain_orphans(&mut self) -> Vec<libc::pid_t> {
        std::mem::take(&mut self.orphans)
    }
}

#[cfg(test)]
mod tests {
    use super::CgiTable;

    #[test]
    fn pipes_point_to_their_client() {
        let mut table = CgiTable::default();
        table.add_pipe(10, 4);
        table.add_pipe(11, 4);
        assert_eq!(table.owner_of(10), Some(4));
        assert_eq!(table.owner_of(11), Some(4));
        table.forget_pipe(10);
        assert_eq!(table.owner_of(10), None);
        assert_eq!(table.owner_of(11), Some(4));
        assert!(table.is_empty());
    }

    #[test]
    fn orphans_are_drained_once() {
        let mut table = CgiTable::default();
        table.push_orphan(100);
        table.push_orphan(101);
        assert_eq!(table.drain_orphans(), vec![100, 101]);
        assert!(table.drain_orphans().is_empty());
    }
}
