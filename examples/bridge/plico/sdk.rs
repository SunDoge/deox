//! An application-owned, headless SDK. Only the API below is visible to Deox.
use deox_ffi as deox;
use plico_tree::testing::prelude::*;

#[deox::export]
#[derive(Clone)]
pub struct Button {
    key: u64,
    label: String,
}

#[derive(Default)]
struct Model {
    control: Option<Button>,
    clicked: bool,
}

#[deox::export]
pub struct Page(TreeTester<TestState<Model>>);

impl Default for Page {
    fn default() -> Self {
        Self::new()
    }
}

#[deox::export]
impl Page {
    pub fn new() -> Self {
        Page(TreeTester::render_with(
            Size::new(320., 120.),
            Model::default(),
            |state, ui| {
                if let Some(b) = &state.control {
                    state.clicked |= button(b.label.as_str())
                        .key(b.key)
                        .primary()
                        .show(ui)
                        .clicked();
                }
            },
        ))
    }
}

#[deox::export]
impl Button {
    pub fn new(key: u64, label: &str) -> Self {
        Self {
            key,
            label: label.to_owned(),
        }
    }

    pub fn show(&self, page: &mut Page) -> u64 {
        page.0.set_model(Model {
            control: Some(self.clone()),
            clicked: false,
        });
        page.0.node_id(SemanticRole::Button, &self.label)
    }

    pub fn activate(&self, page: &mut Page, on_click: &mut dyn FnMut()) {
        page.0.activate(SemanticRole::Button, &self.label);
        if std::mem::take(&mut page.0.view_mut().model.clicked) {
            on_click();
        }
    }
}
