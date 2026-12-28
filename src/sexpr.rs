//! The file format of KiCad: read, change, write. A file that is read and written again keeps all its data.

use crate::Res;

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Atom(String),
    Str(String),
    List(Vec<Node>),
}

pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A number the way KiCad writes it: no more than 6 decimals, no zeros at the end.
pub fn num(value: f64) -> String {
    let text = format!("{value:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" { "0".into() } else { text.into() }
}

pub fn parse(text: &str) -> Res<Node> {
    let bytes = text.as_bytes();
    let mut stack: Vec<Vec<Node>> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => {
                stack.push(Vec::new());
                i += 1;
            }
            b')' => {
                let done = Node::List(stack.pop().ok_or(format!("')' too many at byte {i}"))?);
                i += 1;
                match stack.last_mut() {
                    Some(parent) => parent.push(done),
                    None => {
                        return if text[i..].trim().is_empty() {
                            Ok(done)
                        } else {
                            Err(format!("text after the end at byte {i}"))
                        };
                    }
                }
            }
            b'"' => {
                let mut out = String::new();
                i += 1;
                let mut from = i;
                loop {
                    match bytes.get(i) {
                        None => return Err("a text has no end".into()),
                        Some(b'"') => {
                            out.push_str(&text[from..i]);
                            i += 1;
                            break;
                        }
                        Some(b'\\') => {
                            out.push_str(&text[from..i]);
                            let c = text[i + 1..].chars().next().ok_or("a text has no end")?;
                            out.push(match c {
                                'n' => '\n',
                                'r' => '\r',
                                't' => '\t',
                                c => c,
                            });
                            i += 1 + c.len_utf8();
                            from = i;
                        }
                        Some(_) => i += 1,
                    }
                }
                stack.last_mut().ok_or("text outside of a list")?.push(Node::Str(out));
            }
            c if c.is_ascii_whitespace() => i += 1,
            _ => {
                let from = i;
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && !matches!(bytes[i], b'(' | b')' | b'"')
                {
                    i += 1;
                }
                stack
                    .last_mut()
                    .ok_or("text outside of a list")?
                    .push(Node::Atom(text[from..i].into()));
            }
        }
    }
    Err("the file ends in the middle".into())
}

/// For text that this program writes itself.
pub fn make(text: &str) -> Node {
    parse(text).unwrap_or_else(|e| panic!("wrong template: {e}: {text}"))
}

impl Node {
    pub fn items(&self) -> &[Node] {
        match self {
            Node::List(v) => v,
            _ => &[],
        }
    }

    pub fn items_mut(&mut self) -> &mut Vec<Node> {
        match self {
            Node::List(v) => v,
            _ => panic!("not a list"),
        }
    }

    pub fn text(&self) -> &str {
        match self {
            Node::Atom(s) | Node::Str(s) => s,
            Node::List(_) => "",
        }
    }

    pub fn head(&self) -> &str {
        self.items().first().map_or("", |n| n.text())
    }

    pub fn is(&self, name: &str) -> bool {
        matches!(self, Node::List(_)) && self.head() == name
    }

    pub fn arg(&self, index: usize) -> &str {
        self.items().get(index).map_or("", |n| n.text())
    }

    pub fn num(&self, index: usize) -> f64 {
        self.arg(index).parse().unwrap_or(0.0)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.items().iter().filter(move |n| n.is(name))
    }

    pub fn get(&self, name: &str) -> Option<&Node> {
        self.items().iter().find(|n| n.is(name))
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Node> {
        self.items_mut().iter_mut().find(|n| n.is(name))
    }

    /// The first value of a child: `(unit 1)` gives "1".
    pub fn value(&self, name: &str) -> &str {
        self.get(name).map_or("", |n| n.arg(1))
    }

    /// `(at X Y ANGLE)`
    pub fn at(&self) -> (f64, f64, f64) {
        self.get("at").map_or((0.0, 0.0, 0.0), |n| (n.num(1), n.num(2), n.num(3)))
    }

    pub fn set(&mut self, node: Node) {
        let name = node.head().to_string();
        match self.get_mut(&name) {
            Some(old) => *old = node,
            None => self.items_mut().push(node),
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.items_mut().retain(|n| !n.is(name));
    }

    /// The value of `(property "NAME" "VALUE" ...)`.
    pub fn property(&self, name: &str) -> &str {
        self.all("property").find(|p| p.arg(1) == name).map_or("", |p| p.arg(2))
    }

    pub fn property_mut(&mut self, name: &str) -> Option<&mut Node> {
        self.items_mut().iter_mut().find(|n| n.is("property") && n.arg(1) == name)
    }

    pub fn write(&self) -> String {
        let mut out = String::new();
        self.write_to(&mut out, 0);
        out.push('\n');
        out
    }

    fn write_to(&self, out: &mut String, depth: usize) {
        match self {
            Node::Atom(s) => out.push_str(s),
            Node::Str(s) => out.push_str(&quote(s)),
            Node::List(items) => {
                out.push('(');
                let mut nested = false;
                let mut column = 0;
                for (i, item) in items.iter().enumerate() {
                    if let Node::List(_) = item {
                        nested = true;
                        // Points stand beside each other, as KiCad writes them.
                        if item.is("xy") && column > 0 && column < 99 {
                            out.push(' ');
                        } else {
                            out.push('\n');
                            out.extend(std::iter::repeat_n('\t', depth + 1));
                            column = 0;
                        }
                        let from = out.len();
                        item.write_to(out, depth + 1);
                        if item.is("xy") {
                            column += out.len() - from + 1;
                        }
                    } else {
                        if i > 0 {
                            out.push(' ');
                        }
                        item.write_to(out, depth);
                    }
                }
                if nested {
                    out.push('\n');
                    out.extend(std::iter::repeat_n('\t', depth));
                }
                out.push(')');
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_keeps_its_data() {
        let text = "(a \"x \\\"y\\\" \\\\ \\n\" -1.5 (b (xy 1 2) (xy 3 4)) () \"\")";
        let node = parse(text).unwrap();
        assert_eq!(node.arg(1), "x \"y\" \\ \n");
        assert_eq!(parse(&node.write()).unwrap(), node);
    }

    #[test]
    fn broken_files_are_refused() {
        for text in ["(a", "(a))", "(a \"b)", "a", ""] {
            assert!(parse(text).is_err(), "{text}");
        }
    }

    #[test]
    fn numbers_look_like_those_of_kicad() {
        assert_eq!(num(1.0), "1");
        assert_eq!(num(-0.0), "0");
        assert_eq!(num(100.50000000001), "100.5");
        assert_eq!(num(-0.9125), "-0.9125");
    }
}
