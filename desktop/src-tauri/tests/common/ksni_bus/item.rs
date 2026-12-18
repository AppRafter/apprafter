// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! The parent-side drivers over the child's REAL served item: the properties
//! the SNI interface serves, the `Activate` method, and the `com.canonical`
//! `.dbusmenu` layout/event pair. Everything reads the wire with zvariant's
//! Structure/Array/Dict primitives (there are no tuple or HashMap downcasts in
//! zvariant 5), and the menu ids are discovered at runtime from the layout's
//! labels — ksni re-keys them on every layout change, so none is ever pinned.

use zbus::blocking::Connection;
use zbus::zvariant::{Array, Dict, ObjectPath, OwnedValue, Structure, Value};

use crate::ksni_bus::protocol::{MENU_IFACE, MENU_PATH, SNI_IFACE, SNI_PATH};

/// One served icon: ARGB32 in network byte order, as ksni serializes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PixmapWire {
    pub width: i32,
    pub height: i32,
    pub data: Vec<u8>,
}

/// The served `ToolTip` property, whole: `(s a(iiay) s s)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolTipWire {
    pub icon_name: String,
    pub pixmap: Vec<PixmapWire>,
    pub title: String,
    pub description: String,
}

/// A layout property's value, narrowed to the shapes the fixture asserts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropValue {
    Text(String),
    Flag(bool),
    Other,
}

/// One menu node as the layout carries it: its id, its properties and children.
#[derive(Debug, Clone)]
pub struct MenuNode {
    pub id: i32,
    pub props: Vec<(String, PropValue)>,
    pub children: Vec<MenuNode>,
}

impl MenuNode {
    /// The node's `label` property, when it carries one as text.
    pub fn label(&self) -> Option<&str> {
        self.props
            .iter()
            .find_map(|(key, value)| match (key.as_str(), value) {
                ("label", PropValue::Text(text)) => Some(text.as_str()),
                _ => None,
            })
    }

    /// The node's `enabled` property, when it carries one (ksni serves the key
    /// only when the item is NOT enabled — the default is omitted).
    pub fn enabled(&self) -> Option<bool> {
        self.props
            .iter()
            .find_map(|(key, value)| match (key.as_str(), value) {
                ("enabled", PropValue::Flag(flag)) => Some(*flag),
                _ => None,
            })
    }

    /// Depth-first search for a node whose label is exactly `label`.
    pub fn by_label(&self, label: &str) -> Option<&MenuNode> {
        if self.label() == Some(label) {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.by_label(label))
    }

    /// Depth-first search for a node whose label starts with `prefix` (the
    /// ineligible Lock's label carries its reason).
    pub fn by_label_prefix(&self, prefix: &str) -> Option<&MenuNode> {
        if self.label().is_some_and(|l| l.starts_with(prefix)) {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.by_label_prefix(prefix))
    }
}

/// The parent's client for one registered item.
pub struct ItemClient<'a> {
    conn: &'a Connection,
    dest: String,
}

impl<'a> ItemClient<'a> {
    /// A client for the item registered under `dest` (the service string the
    /// watcher stand-in recorded).
    pub fn new(conn: &'a Connection, dest: &str) -> Self {
        Self {
            conn,
            dest: dest.to_owned(),
        }
    }

    /// One property read, fresh: the production probe reads the same way.
    pub fn property(&self, name: &str) -> zbus::Result<OwnedValue> {
        let props = zbus::blocking::fdo::PropertiesProxy::builder(self.conn)
            .destination(self.dest.as_str())?
            .path(SNI_PATH)?
            .build()?;
        props
            .get(zbus::names::InterfaceName::try_from(SNI_IFACE)?, name)
            .map_err(zbus::Error::from)
    }

    /// The item's stable SNI `Id`.
    pub fn id(&self) -> zbus::Result<String> {
        Ok(self
            .property("Id")?
            .downcast_ref::<&str>()
            .expect("Id is a string")
            .to_owned())
    }

    /// The item's title.
    pub fn title(&self) -> zbus::Result<String> {
        Ok(self
            .property("Title")?
            .downcast_ref::<&str>()
            .expect("Title is a string")
            .to_owned())
    }

    /// The item's Menu property: the path ksni's own `menu()` answers.
    pub fn menu_path(&self) -> zbus::Result<String> {
        let value = self.property("Menu")?;
        match value.downcast_ref::<ObjectPath>() {
            Ok(path) => Ok(path.to_string()),
            Err(_) => Ok(value
                .downcast_ref::<&str>()
                .expect("Menu is a path")
                .to_owned()),
        }
    }

    /// The served `ToolTip`, parsed whole.
    pub fn tool_tip(&self) -> zbus::Result<ToolTipWire> {
        let value = Value::from(self.property("ToolTip")?);
        Ok(tool_tip_of(&value))
    }

    /// The served `IconPixmap`, parsed whole.
    pub fn icon_pixmap(&self) -> zbus::Result<Vec<PixmapWire>> {
        let value = Value::from(self.property("IconPixmap")?);
        Ok(pixmaps_of(&value))
    }

    /// The left activation, as a host would: `Activate(x, y)`.
    pub fn activate(&self, x: i32, y: i32) -> zbus::Result<()> {
        self.conn.call_method(
            Some(self.dest.as_str()),
            SNI_PATH,
            Some(SNI_IFACE),
            "Activate",
            &(x, y),
        )?;
        Ok(())
    }

    /// The menu layout from the root, full depth, with the two properties the
    /// fixture asserts on. Returns the revision and the parsed tree.
    pub fn layout(&self) -> zbus::Result<(u32, MenuNode)> {
        let reply = self.conn.call_method(
            Some(self.dest.as_str()),
            MENU_PATH,
            Some(MENU_IFACE),
            "GetLayout",
            &(0i32, -1i32, vec!["label".to_owned(), "enabled".to_owned()]),
        )?;
        let body = reply.body();
        // The typed checked decode: the target's signature is exactly the
        // GetLayout wire type `(u(ia{sv}av))` — `(u32, (i32, a{sv},
        // Vec<OwnedValue>))` — so zbus's checked deserialize verifies the
        // reply's shape as part of the call, and no unchecked capture exists.
        type WireNode = (
            i32,
            std::collections::HashMap<String, OwnedValue>,
            Vec<OwnedValue>,
        );
        let (revision, (id, wire_props, wire_children)) = body.deserialize::<(u32, WireNode)>()?;
        // The typed root fields build the node directly: property values ride
        // through `Value::from` into the existing `prop_of` narrowing, child
        // nodes ride through `Value::from` into the existing recursive
        // `menu_node_of` parser.
        let root = MenuNode {
            id,
            props: wire_props
                .into_iter()
                .map(|(key, value)| (key, prop_of(&Value::from(value))))
                .collect(),
            children: wire_children
                .into_iter()
                .map(|value| menu_node_of(&Value::from(value)))
                .collect(),
        };
        Ok((revision, root))
    }

    /// One menu event, as a host delivers a click.
    pub fn click(&self, id: i32) -> zbus::Result<()> {
        self.conn.call_method(
            Some(self.dest.as_str()),
            MENU_PATH,
            Some(MENU_IFACE),
            "Event",
            &(id, "clicked", Value::U32(0), 0u32),
        )?;
        Ok(())
    }
}

fn unwrap_variant<'v>(value: &'v Value<'v>) -> &'v Value<'v> {
    match value {
        Value::Value(inner) => inner,
        other => other,
    }
}

fn bytes_of(value: &Value<'_>) -> Vec<u8> {
    let array = value
        .downcast_ref::<Array>()
        .expect("icon data is an array of bytes");
    array
        .inner()
        .iter()
        .map(|byte| byte.downcast_ref::<u8>().expect("icon data is bytes"))
        .collect()
}

fn pixmap_of(value: &Value<'_>) -> PixmapWire {
    let structure =
        Structure::try_from(unwrap_variant(value).clone()).expect("a pixmap is a structure");
    let fields = structure.fields();
    PixmapWire {
        width: fields[0].downcast_ref::<i32>().expect("a pixmap width"),
        height: fields[1].downcast_ref::<i32>().expect("a pixmap height"),
        data: bytes_of(&fields[2]),
    }
}

fn pixmaps_of(value: &Value<'_>) -> Vec<PixmapWire> {
    let array = value.downcast_ref::<Array>().expect("pixmaps are an array");
    array.inner().iter().map(pixmap_of).collect()
}

fn tool_tip_of(value: &Value<'_>) -> ToolTipWire {
    let structure =
        Structure::try_from(unwrap_variant(value).clone()).expect("a tool tip is a structure");
    let fields = structure.fields();
    ToolTipWire {
        icon_name: fields[0]
            .downcast_ref::<&str>()
            .expect("the tip's icon name")
            .to_owned(),
        pixmap: pixmaps_of(&fields[1]),
        title: fields[2]
            .downcast_ref::<&str>()
            .expect("the tip's title")
            .to_owned(),
        description: fields[3]
            .downcast_ref::<&str>()
            .expect("the tip's description")
            .to_owned(),
    }
}

fn prop_of(value: &Value<'_>) -> PropValue {
    // zvariant's downcasts look through a variant wrapper transparently, so a
    // bare or wrapped `s`/`b` both arrive here.
    if let Ok(text) = value.downcast_ref::<&str>() {
        return PropValue::Text(text.to_owned());
    }
    if let Ok(flag) = value.downcast_ref::<bool>() {
        return PropValue::Flag(flag);
    }
    PropValue::Other
}

fn props_of(value: &Value<'_>) -> Vec<(String, PropValue)> {
    let dict = value.downcast_ref::<Dict>().expect("props are a dict");
    dict.iter()
        .map(|(key, value)| {
            (
                key.downcast_ref::<&str>()
                    .expect("prop keys are strings")
                    .to_owned(),
                prop_of(value),
            )
        })
        .collect()
}

fn menu_node_of(value: &Value<'_>) -> MenuNode {
    let structure =
        Structure::try_from(unwrap_variant(value).clone()).expect("a layout node is a structure");
    let fields = structure.fields();
    let id = fields[0].downcast_ref::<i32>().expect("a node id");
    let props = props_of(&fields[1]);
    let children = fields[2]
        .downcast_ref::<Array>()
        .expect("children are an array of nodes")
        .inner()
        .iter()
        .map(menu_node_of)
        .collect();
    MenuNode {
        id,
        props,
        children,
    }
}
