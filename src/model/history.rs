use super::ChartData;
use std::collections::VecDeque;
#[derive(Default)]
pub struct History {
    undo: VecDeque<ChartData>,
    redo: Vec<ChartData>,
}
impl History {
    pub fn record(&mut self, previous: ChartData) {
        if self.undo.len() == 100 {
            self.undo.pop_front();
        }
        self.undo.push_back(previous);
        self.redo.clear();
    }
    pub fn undo(&mut self, current: &mut ChartData) -> bool {
        if let Some(previous) = self.undo.pop_back() {
            self.redo.push(std::mem::replace(current, previous));
            true
        } else {
            false
        }
    }
    pub fn redo(&mut self, current: &mut ChartData) -> bool {
        if let Some(next) = self.redo.pop() {
            self.undo.push_back(std::mem::replace(current, next));
            true
        } else {
            false
        }
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_and_branches() {
        let mut h = History::default();
        let mut c = ChartData::default();
        for i in 0..110 {
            h.record(c.clone());
            c.metadata.title = i.to_string();
        }
        for _ in 0..100 {
            assert!(h.undo(&mut c));
        }
        assert!(!h.undo(&mut c));
        assert_eq!(c.metadata.title, "9");
        assert!(h.redo(&mut c));
        h.record(c.clone());
        assert!(!h.redo(&mut c));
    }
}
