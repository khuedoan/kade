//! Inputs and validated output for panels written in Lua.

use super::{Error, Result};
use crate::lua::{self, Callback};
use kade_protocol::api::client::prompt;
use mlua::{Lua, LuaSerdeExt as _, Value};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};

const MAX_ROWS: usize = 256;
const MAX_DEPTH: usize = 6;

pub(super) struct Panel {
    render: Callback,
    width: i32,
    open: bool,
}

/// A pane supplied to the Lua render function.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Pane {
    /// Identifier that a panel can return to focus this pane.
    pub key: String,
    /// Host that owns the pane.
    pub host: String,
    /// Tab that contains the pane.
    pub tab: String,
    /// Host resource name exposed as `pane` in Lua.
    #[serde(rename = "pane")]
    pub resource: String,
    /// Display label for the pane.
    pub label: String,
    /// Current activity as a Lua state name.
    pub activity: &'static str,
    /// Program status text for this activity.
    pub detail: String,
    /// Whether this pane has focus.
    pub focused: bool,
}

/// Action to take when the user activates a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// Run the named action.
    Action(String),
    /// Focus a pane by its key.
    Focus(String),
    /// Toggle the expansion state of a tree node.
    Tree(String),
}

/// Display data for one row of a panel.
#[derive(Debug)]
pub enum Content {
    /// Section title.
    Heading(String),
    /// Static label.
    Text(String),
    /// Label for an action or a pane link.
    Button(String),
    /// Label for an expandable node.
    Tree(String),
    /// Task label and completion percentage from 0 to 100.
    Progress(String, u8),
    /// Column names for a table.
    Columns(Vec<String>),
    /// Values in one table row.
    Cells(Vec<String>),
}

/// A validated row in display order.
#[derive(Debug)]
pub struct Row {
    /// Number of enclosing tree nodes.
    pub depth: usize,
    /// Text and controls for this row.
    pub content: Content,
    /// Action, if the row accepts input.
    pub target: Option<Target>,
}

type Fields = BTreeMap<String, Value>;

fn fields(value: &Value) -> Result<Fields> {
    lua::entries(lua::table(value)?)
}

fn check_empty(fields: &Fields) -> Result<()> {
    if let Some(key) = fields.keys().next() {
        return Err(Error::UnknownField("panel", key.clone()));
    }

    Ok(())
}

fn text(value: &Value) -> Result<String> {
    let text = lua::string(value)?;
    if text.len() > 512 || !prompt::valid_input(&text) {
        return Err(Error::Constraint(
            "Panel text must fit on one line of up to 512 bytes",
        ));
    }

    Ok(text)
}

fn cells(value: &Value) -> Result<Vec<String>> {
    lua::array(value, 8)?.iter().map(text).collect()
}

fn target(row: &mut Fields) -> Result<Option<Target>> {
    if let Some(action) = row.remove("action") {
        Ok(Some(Target::Action(text(&action)?)))
    } else {
        row.remove("focus")
            .map(|key| text(&key).map(Target::Focus))
            .transpose()
    }
}

impl Panel {
    pub(super) fn parse(lua: &Lua, value: &Value) -> Result<Self> {
        let mut spec = fields(value)?;
        let Some(Value::Function(render)) = spec.remove("render") else {
            return Err(Error::Constraint("A panel requires a render function"));
        };

        let width = spec.remove("width").unwrap_or(Value::Integer(320));
        let width = lua::integer(&width, 200, 600).map_err(|e| e.at("panel width"))?;
        let open = spec
            .remove("open")
            .as_ref()
            .map(lua::boolean)
            .transpose()?
            .unwrap_or(false);
        check_empty(&spec)?;

        Ok(Self {
            render: Callback::new(lua, render),
            width,
            open,
        })
    }

    pub(super) const fn width(&self) -> i32 {
        self.width
    }

    pub(super) const fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn render<'panes>(
        &self,
        host: &str,
        panes: impl IntoIterator<Item = &'panes Pane>,
    ) -> Result<Vec<Row>> {
        let lua = &self.render.lua;
        let input = lua.create_table()?;
        let items = lua.create_table()?;
        input.raw_set("host", host)?;
        for (index, pane) in (1_i64..).zip(panes) {
            if pane.focused {
                input.raw_set("pane", pane.resource.as_str())?;
            }
            items.raw_set(index, lua.to_value(pane)?)?;
        }
        input.raw_set("panes", items)?;
        let result = self.render.call(input)?;
        let mut rows = Rows::default();
        rows.parse(&result, 0)?;
        Ok(rows.rows)
    }
}

#[derive(Default)]
struct Rows {
    rows: Vec<Row>,
    trees: HashSet<String>,
}

impl Rows {
    fn push(&mut self, depth: usize, content: Content, target: Option<Target>) -> Result<()> {
        if self.rows.len() >= MAX_ROWS {
            return Err(Error::PanelLimit("rows", MAX_ROWS));
        }

        self.rows.push(Row {
            depth,
            content,
            target,
        });
        Ok(())
    }

    fn parse(&mut self, value: &Value, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(Error::PanelLimit("tree levels", MAX_DEPTH));
        }

        for value in lua::array(value, MAX_ROWS)? {
            let mut row = fields(&value)?;
            let kind = lua::string(&row.remove("type").ok_or(Error::Missing("row type"))?)?;
            if kind == "table" {
                self.table(depth, &mut row)?;
            } else {
                self.labeled_row(depth, &kind, &mut row)?;
            }
            check_empty(&row)?;
        }

        Ok(())
    }

    fn table(&mut self, depth: usize, row: &mut Fields) -> Result<()> {
        let headers = cells(
            &row.remove("columns")
                .ok_or(Error::Missing("table columns"))?,
        )?;
        let count = headers.len();
        if count == 0 {
            return Err(Error::Constraint("Table requires at least one column"));
        }
        self.push(depth, Content::Columns(headers), None)?;

        let values = row.remove("rows").ok_or(Error::Missing("table rows"))?;
        for value in lua::array(&values, MAX_ROWS)? {
            let mut data = fields(&value)?;
            let cells = cells(&data.remove("cells").ok_or(Error::Missing("cells"))?)?;
            if cells.len() != count {
                return Err(Error::Constraint("Cell count must match column count"));
            }
            self.push(depth, Content::Cells(cells), target(&mut data)?)?;
            check_empty(&data)?;
        }

        Ok(())
    }

    fn labeled_row(&mut self, depth: usize, kind: &str, row: &mut Fields) -> Result<()> {
        let label = text(&row.remove("text").ok_or(Error::Missing("panel text"))?)?;
        match kind {
            "heading" => self.push(depth, Content::Heading(label), None)?,
            "text" => self.push(depth, Content::Text(label), None)?,
            "button" => {
                let target = target(row)?
                    .ok_or(Error::Constraint("Button requires an action or focus key"))?;
                self.push(depth, Content::Button(label), Some(target))?;
            }
            "progress" => {
                let value = row
                    .remove("value")
                    .ok_or(Error::Missing("progress value"))?;
                let percent = lua::integer(&value, 0, 100).map_err(|e| e.at("progress value"))?;
                self.push(depth, Content::Progress(label, percent), None)?;
            }
            "tree" => {
                let id = text(&row.remove("id").ok_or(Error::Missing("tree ID"))?)?;
                if id.is_empty() || !self.trees.insert(id.clone()) {
                    return Err(Error::Constraint("Use a unique tree ID"));
                }

                self.push(depth, Content::Tree(label), Some(Target::Tree(id)))?;
                self.parse(
                    &row.remove("children")
                        .ok_or(Error::Missing("tree children"))?,
                    depth + 1,
                )?;
            }
            _ => return Err(Error::Unknown("panel row type", kind.to_owned())),
        }

        Ok(())
    }
}
