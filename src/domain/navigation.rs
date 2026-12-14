#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HistoryDirection {
    Back,
    Forward,
}

/// History for a view that owns its current location separately.
#[derive(Clone, Debug)]
pub struct History<T> {
    back_stack: Vec<T>,
    forward_stack: Vec<T>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self {
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
        }
    }
}

impl<T: Clone + Eq> History<T> {
    pub fn retain(&mut self, keep: impl Fn(&T) -> bool) {
        self.back_stack.retain(&keep);
        self.forward_stack.retain(keep);
    }

    pub fn visit(&mut self, current: &T, next: &T) {
        if current != next {
            self.back_stack.push(current.clone());
            self.forward_stack.clear();
        }
    }

    pub fn peek(&self, direction: HistoryDirection) -> Option<&T> {
        match direction {
            HistoryDirection::Back => self.back_stack.last(),
            HistoryDirection::Forward => self.forward_stack.last(),
        }
    }

    pub fn step(&mut self, current: &T, direction: HistoryDirection) -> Option<T> {
        let (source, destination) = match direction {
            HistoryDirection::Back => (&mut self.back_stack, &mut self.forward_stack),
            HistoryDirection::Forward => (&mut self.forward_stack, &mut self.back_stack),
        };
        while source.last() == Some(current) {
            source.pop();
        }
        let next = source.pop()?;
        destination.push(current.clone());
        Some(next)
    }
}

pub fn selection_index(current: Option<usize>, len: usize, down: bool) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match (current, down) {
        (Some(index), true) => index.saturating_add(1).min(last),
        (Some(index), false) => index.saturating_sub(1).min(last),
        (None, true) => 0,
        (None, false) => last,
    })
}

#[cfg(test)]
mod tests {
    use super::{History, HistoryDirection::*, selection_index};
    use crate::domain::{settings::SidebarSection, transfer::remote_path::RemotePath};

    #[test]
    fn directories_commit_successful_steps_and_clear_forward_only_on_new_visits() {
        let root = RemotePath::absolute(b"/").unwrap();
        let etc = root.child(b"etc").unwrap();
        let log = root.child(b"log").unwrap();
        let mut history = History::default();
        history.visit(&root, &etc);
        assert_eq!(history.peek(Back), Some(&root));
        assert_eq!(history.peek(Forward), None);
        assert_eq!(history.step(&etc, Back), Some(root.clone()));
        history.visit(&root, &root);
        assert_eq!(history.peek(Forward), Some(&etc));
        assert_eq!(history.step(&root, Forward), Some(etc.clone()));
        assert_eq!(history.step(&etc, Back), Some(root.clone()));
        history.visit(&root, &log);
        assert_eq!(history.step(&log, Forward), None);
        assert_eq!(history.step(&log, Back), Some(root.clone()));
        assert_eq!(history.step(&root, Back), None);
    }

    #[test]
    fn sidebar_and_settings_history_handle_revisits_and_branching() {
        let mut sidebar = History::default();
        use SidebarSection::*;
        sidebar.visit(&Hosts, &Snippets);
        sidebar.visit(&Snippets, &Keychain);
        assert_eq!(sidebar.step(&Keychain, Back), Some(Snippets));
        assert_eq!(sidebar.step(&Snippets, Forward), Some(Keychain));

        let mut settings = History::default();
        settings.visit(&"Appearance", &"Workspace");
        settings.visit(&"Workspace", &"Keyboard");
        assert_eq!(settings.step(&"Keyboard", Back), Some("Workspace"));
        settings.visit(&"Workspace", &"Backup");
        assert_eq!(settings.step(&"Backup", Forward), None);
        assert_eq!(settings.step(&"Backup", Back), Some("Workspace"));
        assert_eq!(settings.step(&"Workspace", Back), Some("Appearance"));
    }

    #[test]
    fn selection_stays_within_visible_rows() {
        assert_eq!(selection_index(None, 0, true), None);
        assert_eq!(selection_index(None, 3, true), Some(0));
        assert_eq!(selection_index(None, 3, false), Some(2));
        assert_eq!(selection_index(Some(0), 3, false), Some(0));
        assert_eq!(selection_index(Some(2), 3, true), Some(2));
        assert_eq!(selection_index(Some(1), 3, true), Some(2));
    }
}
