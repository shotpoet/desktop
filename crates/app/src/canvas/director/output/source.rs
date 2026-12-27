//! 渲染时固定场景与草稿中的角色图，上传前和加入画布前都按同一份内容核对

use super::characters::{self, Picture};
use super::*;

#[derive(Clone)]
pub(in crate::canvas) struct Source {
    pub(super) placement: media::Placement,
    pub(super) scene: Arc<Value>,
    position: Option<[Option<f64>; 2]>,
    cast: Option<Vec<Picture>>,
}

fn position(node: &Value) -> [Option<f64>; 2] {
    [node["x"].as_f64(), node["y"].as_f64()]
}

impl Source {
    pub(super) fn capture(canvas: &Canvas, id: &str, scene: Value, drafts: bool) -> Option<Self> {
        let placement = media::Placement::capture(canvas, id)?;
        let node = placement.local(canvas)?;
        let position = (!canvas.auto).then(|| position(node));
        let cast = drafts.then(|| characters::cast(&scene, &canvas.nodes));
        let source = Self { placement, scene: Arc::new(scene), position, cast };
        source.current(canvas).then_some(source)
    }

    fn checks(&self, node: &Value, nodes: &[Value]) -> bool {
        node["kind"] == "tool"
            && self.position.is_none_or(|expected| position(node) == expected)
            && merge::same(&node["scene"], &self.scene)
            && self.cast.as_ref().is_none_or(|images| characters::cast(&self.scene, nodes) == *images)
    }

    pub(super) fn current(&self, canvas: &Canvas) -> bool {
        self.placement.local(canvas).is_some_and(|node| self.checks(node, &canvas.nodes))
    }

    pub(in crate::canvas) fn matches(&self, snapshot: &Snapshot) -> bool {
        self.placement.remote(snapshot).is_some_and(|node| self.checks(node, &snapshot.content.nodes))
    }
}
