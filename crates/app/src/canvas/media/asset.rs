//! 当前选用的生成结果或上传文件。资源操作只作用于打开菜单时选中的原件

use super::*;

#[derive(Clone, PartialEq)]
pub(in crate::canvas) struct Asset {
    pub(in crate::canvas) node: String,
    pub(in crate::canvas) id: String,
    pub(in crate::canvas) index: usize,
    generation: String,
    kind: String,
}

impl Asset {
    pub(in crate::canvas) fn from_node(node: &Value) -> Option<Self> {
        let out = output(node);
        if !matches!(node["kind"].as_str(), Some("asset" | "generation")) || !layout::output_ready(out) {
            return None;
        }
        Some(Self {
            node: key(node).to_owned(),
            id: out["id"].as_str()?.to_owned(),
            index: layout::output_index(node),
            generation: key(&node["generation"]).to_owned(),
            kind: media(node).to_owned(),
        })
    }

    pub(in crate::canvas) fn selected(canvas: &Canvas) -> Option<Self> {
        let [id] = canvas.selected.as_slice() else { return None };
        if !canvas.owner() || canvas.denied || !canvas.boxes.contains_key(id) || canvas.in_run(id) {
            return None;
        }
        Self::from_node(canvas.node(id)?)
    }

    pub(in crate::canvas) fn current(&self, canvas: &Canvas) -> bool {
        canvas.owner()
            && !canvas.denied
            && !canvas.in_run(&self.node)
            && canvas.boxes.contains_key(&self.node)
            && canvas.node(&self.node).and_then(Self::from_node).as_ref() == Some(self)
    }

    pub(in crate::canvas) fn verify(
        &self,
        canvas: &mut Canvas,
        snapshot: Result<Snapshot, Error>,
        cx: &mut Context<Canvas>,
    ) -> Result<(), Error> {
        let snapshot = canvas.check_media_access(snapshot, cx)?;
        if !self.current(canvas) || canvas.media_source(&snapshot, &self.node).and_then(Self::from_node).as_ref() != Some(self) {
            canvas.load(true, cx);
            return Err(Error::Server(t("canvas.history.changed")));
        }
        Ok(())
    }
}
