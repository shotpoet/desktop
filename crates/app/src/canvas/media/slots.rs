//! 正在处理的媒体任务，按节点与操作登记，不同节点互不影响。关闭画布前等待全部结束

use std::rc::{Rc, Weak};

#[derive(Clone, Copy, PartialEq)]
pub(in crate::canvas) enum Op {
    Import,
    Audio,
    Extract,
    Picture,
    Motion,
    Render,
    Replace,
    Finalize,
    Erase,
}

struct Entry {
    node: String,
    op: Op,
}

/// 任务持有的登记，释放后任务结束。结束时要继续关闭画布的任务先释放再关闭
#[must_use]
pub(in crate::canvas) struct Slot {
    _entry: Rc<Entry>,
}

#[derive(Default)]
pub(in crate::canvas) struct Slots(Vec<Weak<Entry>>);

impl Slots {
    pub(in crate::canvas) fn take(&mut self, node: &str, op: Op) -> Slot {
        let entry = Rc::new(Entry { node: node.to_owned(), op });
        self.0.retain(|slot| slot.strong_count() > 0);
        self.0.push(Rc::downgrade(&entry));
        Slot { _entry: entry }
    }

    fn entries(&self) -> impl Iterator<Item = Rc<Entry>> + '_ {
        self.0.iter().filter_map(Weak::upgrade)
    }

    pub(in crate::canvas) fn held(&self, node: &str, op: Op) -> bool {
        self.entries().any(|entry| entry.op == op && entry.node == node)
    }

    /// 节点上有没有任何任务，替换节点内容前需要全部结束
    pub(in crate::canvas) fn on(&self, node: &str) -> bool {
        self.entries().any(|entry| entry.node == node)
    }

    pub(in crate::canvas) fn active(&self) -> bool {
        self.entries().next().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_on_different_nodes_stay_independent() {
        let mut slots = Slots::default();
        let first = slots.take("a", Op::Audio);
        let second = slots.take("b", Op::Audio);
        let again = slots.take("a", Op::Audio);
        assert!(slots.held("a", Op::Audio) && slots.held("b", Op::Audio) && !slots.held("a", Op::Picture));
        drop(first);
        assert!(slots.held("a", Op::Audio));
        drop(again);
        assert!(!slots.on("a") && slots.active());
        drop(second);
        assert!(!slots.active());
    }
}
