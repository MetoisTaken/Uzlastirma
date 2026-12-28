//! Small namespace/qname-preserving XML DOM for WordprocessingML.
//!
//! quick-xml only parses events; we keep qualified names and attribute order so
//! round-tripped DOCX parts stay valid for Word. Text and attributes are decoded
//! on read and escaped on write.

use quick_xml::events::Event;
use quick_xml::Reader;

#[derive(Clone, Debug)]
pub enum Node {
    Element(Element),
    Text(String),
    CData(String),
    Comment(String),
    Pi(String, Option<String>),
}

#[derive(Clone, Debug)]
pub struct Element {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
}

impl Element {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }

    pub fn with_attr(mut self, key: &str, value: &str) -> Self {
        self.set_attr(key, value);
        self
    }

    pub fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or(&self.name)
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    pub fn set_attr(&mut self, key: &str, value: &str) {
        if let Some(pair) = self.attrs.iter_mut().find(|(k, _)| k == key) {
            pair.1 = value.to_string();
        } else {
            self.attrs.push((key.to_string(), value.to_string()));
        }
    }

    pub fn element_children(&self) -> impl Iterator<Item = &Element> {
        self.children.iter().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            _ => None,
        })
    }

    pub fn element_children_mut(&mut self) -> impl Iterator<Item = &mut Element> {
        self.children.iter_mut().filter_map(|n| match n {
            Node::Element(e) => Some(e),
            _ => None,
        })
    }

    /// Concatenated text content (all descendant Text/CData nodes).
    pub fn inner_text(&self) -> String {
        let mut out = String::new();
        collect_text(self, &mut out);
        out
    }

    /// Preorder traversal of mutable elements (self first).
    pub fn for_each_element_mut(&mut self, callback: &mut dyn FnMut(&mut Element)) {
        callback(self);
        for child in &mut self.children {
            if let Node::Element(element) = child {
                element.for_each_element_mut(callback);
            }
        }
    }

    pub fn descendants_local(&self, local: &str) -> Vec<&Element> {
        let mut result = Vec::new();
        collect_descendants(self, local, &mut result);
        result
    }
}

pub fn element_at_path<'a>(root: &'a Element, path: &[usize]) -> Option<&'a Element> {
    let mut current = root;
    for &index in path {
        match current.children.get(index) {
            Some(Node::Element(element)) => current = element,
            _ => return None,
        }
    }
    Some(current)
}

pub fn direct_child_index(element: &Element, local: &str) -> Option<usize> {
    element.children.iter().position(
        |node| matches!(node, Node::Element(child) if child.local() == local),
    )
}

/// Returns the direct child element with the given local name, inserting a new
/// empty `w:<local>` node at index 0 when absent (pPr/rPr/tcPr/trPr/tblPr).
pub fn ensure_first_child<'a>(element: &'a mut Element, local: &str) -> &'a mut Element {
    if let Some(index) = direct_child_index(element, local) {
        return match &mut element.children[index] {
            Node::Element(child) => child,
            _ => unreachable!(),
        };
    }
    element
        .children
        .insert(0, Node::Element(Element::new(&format!("w:{local}"))));
    match &mut element.children[0] {
        Node::Element(child) => child,
        _ => unreachable!(),
    }
}

/// Inserts a `w:<local>` child at its schema position according to `order`.
pub fn get_or_insert_ordered<'a>(
    element: &'a mut Element,
    local: &str,
    order: &[&str],
) -> &'a mut Element {
    if let Some(index) = direct_child_index(element, local) {
        return match &mut element.children[index] {
            Node::Element(child) => child,
            _ => unreachable!(),
        };
    }
    let rank = |name: &str| order.iter().position(|candidate| *candidate == name).unwrap_or(usize::MAX);
    let new_rank = rank(local);
    let mut insert_at = element.children.len();
    for (index, node) in element.children.iter().enumerate() {
        if let Node::Element(child) = node {
            if rank(child.local()) > new_rank {
                insert_at = index;
                break;
            }
        }
    }
    element
        .children
        .insert(insert_at, Node::Element(Element::new(&format!("w:{local}"))));
    match &mut element.children[insert_at] {
        Node::Element(child) => child,
        _ => unreachable!(),
    }
}

pub fn remove_node_at_path(root: &mut Element, path: &[usize]) -> Option<Node> {
    if path.is_empty() {
        return None;
    }
    let parent = element_at_path_mut(root, &path[..path.len() - 1])?;
    let index = *path.last()?;
    if index < parent.children.len() {
        Some(parent.children.remove(index))
    } else {
        None
    }
}

/// Removes several non-overlapping descendant paths (sorts descending so indices stay valid).
pub fn remove_paths(root: &mut Element, paths: &[Vec<usize>]) {
    let mut sorted: Vec<Vec<usize>> = paths.to_vec();
    sorted.sort_by(|a, b| b.cmp(a));
    for path in sorted {
        let _ = remove_node_at_path(root, &path);
    }
}

/// Collects paths (child-index vectors) of every descendant element matching predicate.
pub fn collect_descendant_paths<F: Fn(&Element) -> bool>(root: &Element, predicate: &F) -> Vec<Vec<usize>> {
    fn walk<F: Fn(&Element) -> bool>(
        element: &Element,
        path: &mut Vec<usize>,
        predicate: &F,
        out: &mut Vec<Vec<usize>>,
    ) {
        for (index, node) in element.children.iter().enumerate() {
            if let Node::Element(child) = node {
                path.push(index);
                if predicate(child) {
                    out.push(path.clone());
                }
                walk(child, path, predicate, out);
                path.pop();
            }
        }
    }
    let mut out = Vec::new();
    walk(root, &mut Vec::new(), predicate, &mut out);
    out
}

/// Removes every descendant element matching the predicate (and its subtree).
pub fn remove_descendants_matching<F: Fn(&Element) -> bool>(element: &mut Element, predicate: &F) -> usize {
    let mut removed = 0usize;
    let children = std::mem::take(&mut element.children);
    let mut kept = Vec::with_capacity(children.len());
    for mut node in children {
        match &mut node {
            Node::Element(child) => {
                if predicate(child) {
                    removed += 1;
                } else {
                    removed += remove_descendants_matching(child, predicate);
                    kept.push(node);
                }
            }
            _ => kept.push(node),
        }
    }
    element.children = kept;
    removed
}

fn collect_text(element: &Element, out: &mut String) {
    for child in &element.children {
        match child {
            Node::Text(text) | Node::CData(text) => out.push_str(text),
            Node::Element(element) => collect_text(element, out),
            _ => {}
        }
    }
}

fn collect_descendants<'a>(element: &'a Element, local: &str, out: &mut Vec<&'a Element>) {
    for child in &element.children {
        if let Node::Element(child) = child {
            if child.local() == local {
                out.push(child);
            }
            collect_descendants(child, local, out);
        }
    }
}

pub fn element_at_path_mut<'a>(root: &'a mut Element, path: &[usize]) -> Option<&'a mut Element> {
    let mut current = root;
    for &index in path {
        match current.children.get_mut(index) {
            Some(Node::Element(element)) => current = element,
            _ => return None,
        }
    }
    Some(current)
}

pub fn parse(xml: &str) -> Result<Element, String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut stack: Vec<Element> = Vec::new();
    let mut root: Option<Element> = None;

    fn append(stack: &mut Vec<Element>, root: &mut Option<Element>, node: Node) {
        if let Some(parent) = stack.last_mut() {
            parent.children.push(node);
        } else if root.is_none() {
            if let Node::Element(element) = node {
                *root = Some(element);
            }
        }
    }

    fn make_element(start: &quick_xml::events::BytesStart<'_>) -> Result<Element, String> {
        let name = start.name().as_ref().to_string();
        let mut element = Element::new(&name);
        for attribute in start.attributes() {
            let attribute = attribute.map_err(|e| e.to_string())?;
            let key = attribute.key.as_ref().to_string();
            let raw = attribute.value;
            let value = quick_xml::escape::unescape(&raw)
                .map(|c| c.into_owned())
                .unwrap_or_else(|_| raw.to_string());
            element.attrs.push((key, value));
        }
        Ok(element)
    }

    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(start) => {
                let element = make_element(&start)?;
                stack.push(element);
            }
            Event::Empty(start) => {
                let element = make_element(&start)?;
                append(&mut stack, &mut root, Node::Element(element));
            }
            Event::End(_) => {
                if let Some(element) = stack.pop() {
                    append(&mut stack, &mut root, Node::Element(element));
                }
            }
            Event::Text(text) => {
                let raw: &str = text.as_ref();
                let decoded = quick_xml::escape::unescape(raw)
                    .map(|c| c.into_owned())
                    .unwrap_or_else(|_| raw.to_string());
                append(&mut stack, &mut root, Node::Text(decoded));
            }
            Event::GeneralRef(reference) => {
                let raw = format!("&{};", reference.into_inner());
                let decoded = quick_xml::escape::unescape(&raw)
                    .map(|c| c.into_owned())
                    .unwrap_or(raw);
                append(&mut stack, &mut root, Node::Text(decoded));
            }
            Event::CData(text) => {
                append(
                    &mut stack,
                    &mut root,
                    Node::CData(text.into_inner().into_owned()),
                );
            }
            Event::Comment(comment) => {
                let content = comment.as_ref().to_string();
                append(&mut stack, &mut root, Node::Comment(content));
            }
            Event::PI(pi) => {
                let raw = pi.as_ref().to_string();
                let mut parts = raw.splitn(2, ' ');
                let name = parts.next().unwrap_or("").to_string();
                let data = parts.next().map(str::to_string);
                append(&mut stack, &mut root, Node::Pi(name, data));
            }
            Event::Decl(_) | Event::DocType(_) => {}
            Event::Eof => break,
        }
    }
    root.ok_or_else(|| "XML kök öğesi bulunamadı.".to_string())
}

pub fn serialize(root: &Element) -> String {
    let mut out = String::with_capacity(4096);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\r\n");
    write_node_element(root, &mut out);
    out
}

fn write_node_element(element: &Element, out: &mut String) {
    out.push('<');
    out.push_str(&element.name);
    for (key, value) in &element.attrs {
        out.push(' ');
        out.push_str(key);
        out.push_str("=\"");
        escape_attr_into(value, out);
        out.push('"');
    }
    if element.children.is_empty() {
        out.push_str("/>");
        return;
    }
    out.push('>');
    for child in &element.children {
        match child {
            Node::Element(child) => write_node_element(child, out),
            Node::Text(text) => escape_text_into(text, out),
            Node::CData(text) => {
                out.push_str("<![CDATA[");
                out.push_str(text);
                out.push_str("]]>");
            }
            Node::Comment(comment) => {
                out.push_str("<!--");
                out.push_str(comment);
                out.push_str("-->");
            }
            Node::Pi(name, data) => {
                out.push_str("<?");
                out.push_str(name);
                if let Some(data) = data {
                    out.push(' ');
                    out.push_str(data);
                }
                out.push_str("?>");
            }
        }
    }
    out.push_str("</");
    out.push_str(&element.name);
    out.push('>');
}

fn escape_text_into(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\r' => out.push_str("&#13;"),
            _ => out.push(c),
        }
    }
}

fn escape_attr_into(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' => out.push_str("&#9;"),
            _ => out.push(c),
        }
    }
}
