//! The flat, little-endian stream lives only for the duration of a guest call.
//! Decode before publishing a frame so an invalid reload cannot partially update
//! the Plico tree or replace the application's last known-good snapshot.
use plico_tree::{NodeId, prelude::*};
use std::collections::HashSet;

pub const CAPACITY: usize = 65536;
const MAX_DEPTH: usize = 32;
const MAX_NODES: usize = 4096;

#[derive(Debug)]
pub struct Frame {
    pub snapshot: Vec<u8>,
    nodes: Vec<Node>,
}

#[derive(Debug)]
enum Layout {
    Column,
    Row,
    Card,
    Grid(u8),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct WidgetKey(u64);

#[derive(Debug)]
struct Node {
    key: WidgetKey,
    content: Content,
}

#[derive(Debug)]
enum Content {
    Container(Layout, u8, u8, Vec<Node>),
    Text(u8, u8, String),
    Button(u32, u8, String),
}

type Result<T> = std::result::Result<T, &'static str>;

struct Reader<'a> {
    bytes: &'a [u8],
    actions: HashSet<u32>,
    remaining: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let (first, rest) = self
            .bytes
            .split_at_checked(n)
            .ok_or("truncated Plico frame")?;
        self.bytes = rest;
        Ok(first)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn block(&mut self) -> Result<&'a [u8]> {
        let n = u16::from_le_bytes(self.take(2)?.try_into().unwrap());
        self.take(usize::from(n))
    }

    fn label(&mut self) -> Result<String> {
        std::str::from_utf8(self.block()?)
            .map(str::to_owned)
            .map_err(|_| "invalid UTF-8")
    }

    fn children(&mut self, depth: usize) -> Result<Vec<Node>> {
        if depth > MAX_DEPTH {
            return Err("Plico layout nesting limit exceeded");
        }
        let mut nodes = Vec::new();
        // Siblings must be unambiguous before we publish the candidate.
        // Descendants of separate parents may freely reuse a key.
        let mut keys = HashSet::new();
        while !self.bytes.is_empty() {
            let tag = self.byte()?;
            if tag == 0 {
                return if depth == 0 {
                    Err("unexpected end of layout")
                } else {
                    Ok(nodes)
                };
            }
            self.remaining = self
                .remaining
                .checked_sub(1)
                .ok_or("too many Plico nodes")?;
            let key = WidgetKey(u64::from_le_bytes(self.take(8)?.try_into().unwrap()));
            if !keys.insert(key) {
                return Err(
                    "duplicate sibling widget key (use #[component] or ui.keyed for repeated declarations)",
                );
            }
            let content = match tag {
                1..=4 => {
                    let padding = self.byte()?;
                    let gap = self.byte()?;
                    let layout = match tag {
                        1 => Layout::Column,
                        2 => Layout::Row,
                        3 => Layout::Card,
                        _ => match self.byte()? {
                            n @ 1..=32 => Layout::Grid(n),
                            _ => return Err("expected 1..=32 columns"),
                        },
                    };
                    Content::Container(layout, padding, gap, self.children(depth + 1)?)
                }
                5 => {
                    let size = self.byte()?;
                    let weight = self.byte()?;
                    if size == 0 || !(1..=9).contains(&weight) {
                        return Err("invalid text size or weight");
                    }
                    Content::Text(size, weight, self.label()?)
                }
                6 => {
                    let style = self.byte()?;
                    let action = u32::from_le_bytes(self.take(4)?.try_into().unwrap());
                    if style > 2 || action == 0 || !self.actions.insert(action) {
                        return Err("invalid button style or duplicate/zero action");
                    }
                    Content::Button(action, style, self.label()?)
                }
                _ => return Err("unknown Plico command"),
            };
            nodes.push(Node { key, content });
        }
        if depth != 0 || nodes.is_empty() {
            return Err("unclosed or empty Plico frame");
        }
        Ok(nodes)
    }
}

impl Frame {
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        if bytes.len() > CAPACITY {
            return Err("Plico frame too large");
        }
        let mut reader = Reader {
            bytes,
            actions: HashSet::new(),
            remaining: MAX_NODES,
        };
        let snapshot = reader.block()?;
        if snapshot.len() > CAPACITY - 4 {
            return Err("snapshot does not fit in the next request");
        }
        let nodes = reader.children(0)?;
        Ok(Self {
            snapshot: snapshot.to_vec(),
            nodes,
        })
    }

    pub fn show(&self, ui: &mut Ui<'_>, pending: &mut Option<u32>) {
        show_nodes(&self.nodes, ui, pending, &mut |_, _| {});
    }

    #[cfg(feature = "preview")]
    pub fn show_traced(&self, ui: &mut Ui<'_>, pending: &mut Option<u32>) {
        let mut labels = Vec::new();
        let mut ids = Vec::new();
        show_nodes(&self.nodes, ui, pending, &mut |node, id| {
            if let Content::Text(_, _, label) = &node.content {
                labels.push(label.as_str());
            }
            ids.push((node.key.0, id.raw()));
        });
        println!("PLICO_IDENTITIES {}", serde_json::to_string(&ids).unwrap());
        println!("PLICO_DECLARED {}", serde_json::to_string(&labels).unwrap());
    }
}

fn show_nodes<'a>(
    nodes: &'a [Node],
    ui: &mut Ui<'_>,
    pending: &mut Option<u32>,
    mounted: &mut impl FnMut(&'a Node, NodeId),
) {
    for node in nodes {
        let key = ("deox", node.key);
        let id = match &node.content {
            Content::Container(layout, padding, gap, children) => {
                let padding = f32::from(*padding);
                let gap = f32::from(*gap);
                let content = |ui: &mut Ui<'_>| show_nodes(children, ui, pending, mounted);
                match layout {
                    Layout::Grid(n) => {
                        let grid = grid()
                            .key(key)
                            .width_full()
                            .equal_columns((*n).into())
                            .padding(padding)
                            .gap(gap);
                        ui.container(grid, content).0
                    }
                    _ => {
                        let layout = match layout {
                            Layout::Row => row().wrap(true),
                            Layout::Card => column()
                                .radius(14.)
                                .background(Color::Panel)
                                .border(1., Color::Border),
                            _ => column().width_full(),
                        };
                        layout
                            .key(key)
                            .min_width(0.)
                            .padding(padding)
                            .gap(gap)
                            .show_id(ui, content)
                            .0
                    }
                }
            }
            Content::Text(size, weight, label) => text(label.as_str())
                .key(key)
                .font_size((*size).into())
                .weight(u16::from(*weight) * 100)
                .show_id(ui),
            Content::Button(action, style, label) => {
                let control = button(label.as_str()).key(key);
                let control = match style {
                    1 => control.primary(),
                    2 => control.ghost(),
                    _ => control,
                };
                let (id, response) = control.show_id(ui);
                if response.clicked() {
                    *pending = Some(*action);
                }
                id
            }
        };
        mounted(node, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(out: &mut Vec<u8>, tag: u8, key: u64, fields: &[u8]) {
        out.push(tag);
        out.extend_from_slice(&key.to_le_bytes());
        out.extend_from_slice(fields);
    }

    #[test]
    fn copies_guest_memory_and_decodes_separate_widget_and_action_ids() {
        let mut bytes = vec![2, 0, 17, 42];
        node(&mut bytes, 1, 1, &[8, 10]);
        node(
            &mut bytes,
            6,
            0x8123456789abcdef,
            &[1, 4, 3, 2, 1, 1, 0, b'+'],
        );
        bytes.push(0);
        let frame = Frame::decode(&bytes).unwrap();
        bytes.fill(0);
        assert_eq!(frame.snapshot, [17, 42]);
        let Content::Container(Layout::Column, 8, 10, children) = &frame.nodes[0].content else {
            panic!("missing column")
        };
        assert_eq!(children[0].key, WidgetKey(0x8123456789abcdef));
        assert!(
            matches!(&children[0].content, Content::Button(0x01020304, 1, label) if label == "+")
        );
    }

    #[test]
    fn reordering_keeps_the_mount_even_when_label_and_action_change() {
        let mut tree = plico_tree::Tree::new();
        let mut declare = |rows: &[(u64, u8, u8)]| {
            let mut bytes = vec![0, 0];
            node(&mut bytes, 4, 1, &[0, 8, 2]);
            for &(row_key, action, label) in rows {
                node(&mut bytes, 2, row_key, &[0, 8]);
                // Child keys are local to their parent.
                node(&mut bytes, 5, 2, &[14, 4, 1, 0, label]);
                node(&mut bytes, 6, 3, &[1, action, 0, 0, 0, 1, 0, label]);
                bytes.push(0);
            }
            bytes.push(0);
            let frame = Frame::decode(&bytes).unwrap();
            let mut ids = vec![];
            let mut pending = None;
            let stats = tree.declare(|ui| {
                show_nodes(&frame.nodes, ui, &mut pending, &mut |_, id| ids.push(id));
            });
            assert_eq!(stats.duplicate_keys, 0);
            assert_eq!(pending, None);
            ids
        };
        let before = declare(&[(10, 11, b'a'), (20, 22, b'b')]);
        let after = declare(&[(30, 33, b'c'), (20, 11, b'B'), (10, 22, b'A')]);
        // Postorder per row: text, button, container. The grid is last.
        assert_eq!(before[..3], after[6..9]);
        assert_eq!(before[3..6], after[3..6]);
        assert_eq!(before[6], after[9]);
        let replaced = declare(&[(40, 22, b'A')]);
        assert_ne!(before[1], replaced[1]);
    }

    #[test]
    fn rejects_truncated_fields_and_unbalanced_layouts() {
        let mut good = vec![0, 0];
        node(&mut good, 4, 1, &[0, 8, 2]);
        node(&mut good, 5, 2, &[14, 4, 2, 0, 0xc3, 0xa9]);
        good.push(0);
        assert!(Frame::decode(&good).is_ok());
        for n in 0..good.len() {
            assert!(Frame::decode(&good[..n]).is_err());
        }
        for (tag, fields) in [
            (0, &[][..]),
            (7, &[]),
            (5, &[14, 4, 1, 0, 0xff]),
            (4, &[0, 0, 0, 0]),
            (5, &[14, 10, 0, 0]),
            (6, &[0, 0, 0, 0, 0, 0, 0]),
        ] {
            let mut bad = vec![0, 0];
            node(&mut bad, tag, 1, fields);
            assert!(Frame::decode(&bad).is_err());
        }
    }

    #[test]
    fn bounds_depth_node_count_and_rejects_duplicate_keys_and_actions() {
        let mut deep = vec![0, 0];
        for _ in 0..=MAX_DEPTH {
            node(&mut deep, 1, 1, &[0, 0]);
        }
        deep.extend([0; MAX_DEPTH + 1]);
        assert!(Frame::decode(&deep).unwrap_err().contains("nesting"));
        let mut many = vec![0, 0];
        for i in 0..=MAX_NODES {
            node(&mut many, 5, i as u64, &[12, 4, 0, 0]);
        }
        assert!(Frame::decode(&many).unwrap_err().contains("too many"));
        let mut repeated = vec![0, 0];
        node(&mut repeated, 6, 1, &[0, 1, 0, 0, 0, 1, 0, b'x']);
        let mut conflict = repeated.clone();
        node(&mut conflict, 6, 1, &[0, 2, 0, 0, 0, 1, 0, b'y']);
        assert!(Frame::decode(&conflict).unwrap_err().contains("widget key"));
        node(&mut repeated, 6, 2, &[0, 1, 0, 0, 0, 1, 0, b'x']);
        assert!(Frame::decode(&repeated).unwrap_err().contains("action"));
    }
}
