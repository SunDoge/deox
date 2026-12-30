//! The flat, little-endian stream lives only for the duration of a guest call.
//! Decode before publishing a frame so an invalid reload cannot partially update
//! the Plico tree or replace the application's last known-good snapshot.
use plico_tree::prelude::*;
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

#[derive(Debug)]
enum Node {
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
            let node = match tag {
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
                    Node::Container(layout, padding, gap, self.children(depth + 1)?)
                }
                5 => {
                    let size = self.byte()?;
                    let weight = self.byte()?;
                    if size == 0 || !(1..=9).contains(&weight) {
                        return Err("invalid text size or weight");
                    }
                    Node::Text(size, weight, self.label()?)
                }
                6 => {
                    let style = self.byte()?;
                    let action = u32::from_le_bytes(self.take(4)?.try_into().unwrap());
                    if style > 2 || action == 0 || !self.actions.insert(action) {
                        return Err("invalid button style or duplicate/zero action");
                    }
                    Node::Button(action, style, self.label()?)
                }
                _ => return Err("unknown Plico command"),
            };
            nodes.push(node);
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

    #[cfg(feature = "preview")]
    pub fn trace(&self) {
        fn collect<'a>(nodes: &'a [Node], out: &mut Vec<&'a str>) {
            for node in nodes {
                match node {
                    Node::Container(_, _, _, children) => collect(children, out),
                    Node::Text(_, _, label) => out.push(label),
                    Node::Button(..) => {}
                }
            }
        }
        let mut text = Vec::new();
        collect(&self.nodes, &mut text);
        println!("PLICO_DECLARED {}", serde_json::to_string(&text).unwrap());
    }

    pub fn show(&self, ui: &mut Ui<'_>, pending: &mut Option<u32>) {
        show_nodes(&self.nodes, ui, pending);
    }
}

fn show_nodes(nodes: &[Node], ui: &mut Ui<'_>, pending: &mut Option<u32>) {
    for node in nodes {
        match node {
            Node::Container(layout, padding, gap, children) => {
                let padding = f32::from(*padding);
                let gap = f32::from(*gap);
                let content = |ui: &mut Ui<'_>| show_nodes(children, ui, pending);
                match layout {
                    Layout::Grid(n) => {
                        grid()
                            .width_full()
                            .equal_columns((*n).into())
                            .padding(padding)
                            .gap(gap)
                            .show(ui, content);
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
                            .min_width(0.)
                            .padding(padding)
                            .gap(gap)
                            .show(ui, content);
                    }
                }
            }
            Node::Text(size, weight, label) => {
                text(label.as_str())
                    .font_size((*size).into())
                    .weight(u16::from(*weight) * 100)
                    .show(ui);
            }
            Node::Button(action, style, label) => {
                let control = button(label.as_str()).key(("deox", *action));
                let control = match style {
                    1 => control.primary(),
                    2 => control.ghost(),
                    _ => control,
                };
                if control.show(ui).clicked() {
                    *pending = Some(*action);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_guest_memory_and_keeps_button_identity() {
        let mut bytes = vec![2, 0, 17, 42, 1, 8, 10, 6, 1, 4, 3, 2, 1, 1, 0, b'+', 0];
        let frame = Frame::decode(&bytes).unwrap();
        bytes.fill(0);
        assert_eq!(frame.snapshot, [17, 42]);
        let [Node::Container(Layout::Column, 8, 10, children)] = frame.nodes.as_slice() else {
            panic!("missing column")
        };
        assert!(
            matches!(children.as_slice(), [Node::Button(0x01020304, 1, label)] if label == "+")
        );
        let mut tree = plico_tree::Tree::new();
        let mut pending = None;
        let first = tree.declare(|ui| frame.show(ui, &mut pending));
        assert!(first.created > 0);
        let second = tree.declare(|ui| frame.show(ui, &mut pending));
        assert_eq!(
            (second.duplicate_keys, second.created, second.removed),
            (0, 0, 0)
        );
        assert_eq!(pending, None);
    }

    #[test]
    fn rejects_truncated_fields_and_unbalanced_layouts() {
        let good = [0, 0, 4, 0, 8, 2, 5, 14, 4, 2, 0, 0xc3, 0xa9, 0];
        assert!(Frame::decode(&good).is_ok());
        for n in 0..good.len() {
            assert!(Frame::decode(&good[..n]).is_err());
        }
        for bad in [
            &[0, 0, 0][..],
            &[0, 0, 7],
            &[0, 0, 5, 14, 4, 1, 0, 0xff],
            &[0, 0, 4, 0, 0, 0, 0],
            &[0, 0, 5, 14, 10, 0, 0],
            &[0, 0, 6, 0, 0, 0, 0, 0, 0, 0],
        ] {
            assert!(Frame::decode(bad).is_err());
        }
    }

    #[test]
    fn bounds_depth_node_count_and_rejects_reused_actions() {
        let mut deep = vec![0, 0];
        deep.extend([1, 0, 0].repeat(MAX_DEPTH + 1));
        deep.extend([0; MAX_DEPTH + 1]);
        assert!(Frame::decode(&deep).is_err());
        let mut many = vec![0, 0];
        many.extend([5, 12, 4, 0, 0].repeat(MAX_NODES + 1));
        assert!(Frame::decode(&many).is_err());
        let mut repeated = vec![0, 0];
        repeated.extend([6, 0, 1, 0, 0, 0, 1, 0, b'x'].repeat(2));
        assert!(Frame::decode(&repeated).is_err());
    }
}
