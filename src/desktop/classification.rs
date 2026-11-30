//! Classification pane layout belongs to each window. The controller owns assignments.
use super::*;

/// The button's built-in label ellipsizes first. Reserve the suffix as a separate
/// child so long names cannot displace a shortcut.
pub(super) fn tag_button(button: Button, name: &str, path: &str, shortcut: Option<&str>) -> Button {
    let suffix = shortcut
        .filter(|key| !key.is_empty())
        .map(|key| format!("({key})"));
    let full = suffix
        .as_ref()
        .map_or_else(|| path.to_owned(), |key| format!("{path} {key}"));
    button
        .label(name.to_owned())
        .min_w_0()
        .w_full()
        .accessibility_label(full.clone())
        .tooltip(full)
        .when_some(suffix, |button, key| {
            button.child(div().flex_none().text_size(rems(11. / 16.)).child(key))
        })
}

pub(super) struct PendingLabel {
    sequence: u64,
    tree: String,
    id: u64,
    key: Option<String>,
}

#[derive(Default)]
pub(super) struct Classification {
    pub active: String,
    pub hidden: HashSet<String>,
    pub repeat: Option<(String, String)>,
    pub pending: Option<PendingLabel>,
    pub pane_focus: HashMap<String, FocusHandle>,
}

impl Classification {
    pub fn focus(&mut self, tree: String) {
        self.active = tree;
        self.repeat = None;
        self.pending = None;
    }

    pub fn shortcut_tree(&self, key: &str) -> &str {
        self.repeat
            .as_ref()
            .filter(|(last, _)| last == key)
            .map_or(&self.active, |(_, tree)| tree)
    }

    pub fn next_unmarked(
        &self,
        state: &Value,
        item: Option<&Value>,
        after: Option<&str>,
    ) -> Option<String> {
        let panes: Vec<_> = state["dimensions"]
            .as_array()?
            .iter()
            .filter_map(|dimension| dimension["id"].as_str())
            .filter(|id| !self.hidden.contains(*id))
            .collect();
        let start = after
            .and_then(|tree| panes.iter().position(|id| *id == tree))
            .map_or(0, |index| index + 1);
        panes
            .iter()
            .cycle()
            .skip(start)
            .take(panes.len())
            .copied()
            .find(|tree| {
                item.and_then(|item| item["assignments"][*tree].as_array())
                    .is_none_or(Vec::is_empty)
                    && state["rules"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|rule| rule["tree"] == *tree)
            })
            .map(str::to_owned)
    }
}

impl Desktop {
    pub(super) fn toggle_pane(&mut self, tree: String) {
        if self.classification.hidden.remove(&tree) {
            self.classification.focus(tree);
        } else {
            self.classification.hidden.insert(tree);
            self.reset_classification(false);
        }
    }

    pub(super) fn reset_classification(&mut self, new_item: bool) {
        let active = &self.classification.active;
        if !new_item
            && !self.classification.hidden.contains(active)
            && self.state()["dimensions"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|dimension| dimension["id"] == *active)
        {
            self.classification.focus(active.clone());
            return;
        }
        let next = self
            .classification
            .next_unmarked(self.state(), self.selected(), None)
            .or_else(|| {
                self.state()["dimensions"]
                    .as_array()?
                    .iter()
                    .filter_map(|d| d["id"].as_str())
                    .find(|id| !self.classification.hidden.contains(*id))
                    .map(str::to_owned)
            })
            .unwrap_or_default();
        self.classification.focus(next);
    }

    pub(super) fn classify(
        &mut self,
        command: Value,
        tree: String,
        id: u64,
        shortcut: Option<String>,
    ) {
        self.classification.focus(tree.clone());
        self.label_sequence = self.label_sequence.wrapping_add(1);
        match self
            .host
            .toggle_label(self.label_sequence, command, &self.snapshot)
        {
            Ok(()) => {
                self.classification.pending = Some(PendingLabel {
                    sequence: self.label_sequence,
                    tree,
                    id,
                    key: shortcut,
                })
            }
            Err(error) => self.error = Some(error),
        }
    }

    pub(super) fn dispatch_shortcut(&mut self, command: Value) {
        if command["toggle"] != true {
            self.send(command);
            return;
        }
        let ids = command["ids"].as_array();
        let rules = self.state()["rules"].as_array().into_iter().flatten();
        let matched = rules.filter(|rule| {
            rule["id"] == command["id"] || ids.is_some_and(|ids| ids.contains(&rule["id"]))
        });
        for rule in matched {
            let (Some(key), Some(tree), Some(id)) = (
                rule["shortcut"].as_str(),
                rule["tree"].as_str(),
                rule["id"].as_u64(),
            ) else {
                continue;
            };
            if tree == self.classification.shortcut_tree(key) {
                self.classify(command, tree.to_owned(), id, Some(key.to_owned()));
                return;
            }
        }
    }

    pub(super) fn finish_classification(
        &mut self,
        completed: Option<u64>,
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let Some(pending) = self.classification.pending.as_ref() else {
            return false;
        };
        if completed != Some(pending.sequence) {
            return false;
        }
        let PendingLabel { tree, id, key, .. } = self.classification.pending.take().unwrap();
        let item = self.selected();
        if item
            .and_then(|item| item["assignments"][&tree].as_array())
            .and_then(|path| path.last())
            .and_then(Value::as_u64)
            == Some(id)
        {
            let next = self
                .classification
                .next_unmarked(self.state(), item, Some(&tree));
            self.classification.active = next.unwrap_or_else(|| tree.clone());
            if self.classification.active != tree
                && self.classification_focus.contains_focused(window, cx)
                && let Some(heading) = self
                    .classification
                    .pane_focus
                    .get(&self.classification.active)
            {
                window.focus(heading, cx);
            }
            self.classification.repeat = key.map(|key| (key, tree));
        }
        true
    }
}
