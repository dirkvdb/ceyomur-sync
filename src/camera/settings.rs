use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddrV4;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use roxmltree::{Document, Node};

use super::{camera_agent, field, read_command};

const MENU_QUERY: &str = "3031&str=all";
const CURRENT_QUERY: &str = "3014";

// Only discrete settings with known numeric setters. Never send a menu-provided command.
const EDITABLE: &[(&str, &str)] = &[
    ("2002", "Resolution"),
    ("2007", "Record audio"),
    ("2008", "Date Stamp"),
    ("9001", "Mode"),
    ("9003", "PIR sensitivity"),
    ("9005", "IR LED"),
    ("9009", "Date Format"),
];

#[derive(Clone, Debug)]
pub(crate) struct Setting {
    pub label: String,
    pub choices: Vec<String>,
    pub selected: usize,
    pub original: usize,
    command: &'static str,
    indices: Vec<u16>,
}

#[cfg(feature = "gui")]
impl Setting {
    pub(crate) fn command(&self) -> &'static str {
        self.command
    }

    pub(crate) fn options(&self) -> impl Iterator<Item = (u16, &str)> {
        self.indices
            .iter()
            .copied()
            .zip(self.choices.iter().map(String::as_str))
    }
}

#[cfg(all(test, feature = "gui-test"))]
pub(crate) fn sample_setting() -> Setting {
    Setting {
        label: "Record audio".into(),
        choices: vec!["Off".into(), "On".into()],
        selected: 0,
        original: 0,
        command: "2007",
        indices: vec![0, 1],
    }
}

pub(crate) fn load(address: SocketAddrV4) -> Result<Vec<Setting>> {
    let agent = camera_agent(Duration::from_secs(10));
    read_settings(&mut |query| read_command(&agent, address, query))
}

fn read_settings(send: &mut impl FnMut(&str) -> Result<String>) -> Result<Vec<Setting>> {
    let menu = send(MENU_QUERY).context("reading the camera menu")?;
    let current = send(CURRENT_QUERY).context("reading camera settings")?;
    parse(&menu, &current)
}

fn parse(menu: &str, current: &str) -> Result<Vec<Setting>> {
    let document = Document::parse(menu).context("parsing the camera menu")?;
    let root = document.root_element();
    ensure!(root.has_tag_name("LIST"), "expected a settings menu");
    let document = Document::parse(current).context("parsing current settings")?;
    let values = current_values(document.root_element())?;
    let mut seen = BTreeSet::new();
    let mut settings = Vec::new();
    for item in root.children().filter(|node| node.has_tag_name("Item")) {
        let Some((&command, value)) = values.get_key_value(field(item, "Cmd").unwrap_or_default())
        else {
            continue;
        };
        ensure!(seen.insert(command), "duplicate menu command {command}");
        if let Some(setting) = menu_setting(item, command, *value) {
            settings.push(setting);
        }
    }
    ensure!(!settings.is_empty(), "camera reported no editable settings");
    Ok(settings)
}

fn current_values(root: Node<'_, '_>) -> Result<BTreeMap<&'static str, u16>> {
    ensure!(root.has_tag_name("Function"), "expected current settings");
    let mut values = BTreeMap::new();
    for node in root.children().filter(|node| node.has_tag_name("Cmd")) {
        let id = node.text().unwrap_or_default().trim();
        ensure!(id != CURRENT_QUERY, "camera rejected settings query");
        let Some(&(command, _)) = EDITABLE.iter().find(|&&(cmd, _)| cmd == id) else {
            continue;
        };
        let value = node
            .next_sibling_element()
            .filter(|node| node.has_tag_name("Status"))
            .and_then(|node| node.text())
            .with_context(|| format!("missing value for {id}"))?
            .trim()
            .parse()?;
        ensure!(
            values.insert(command, value).is_none(),
            "duplicate setting {id}"
        );
    }
    Ok(values)
}

fn menu_setting(item: Node<'_, '_>, command: &'static str, value: u16) -> Option<Setting> {
    let label = field(item, "Name")?;
    if !EDITABLE
        .iter()
        .any(|&(cmd, name)| cmd == command && name.eq_ignore_ascii_case(label))
    {
        return None;
    }
    let list = item.children().find(|node| node.has_tag_name("MenuList"))?;
    let (indices, choices) = menu_choices(list)?;
    let selected = indices.iter().position(|&index| index == value)?;
    Some(Setting {
        label: label.to_owned(),
        choices,
        selected,
        original: selected,
        command,
        indices,
    })
}

fn menu_choices(list: Node<'_, '_>) -> Option<(Vec<u16>, Vec<String>)> {
    let mut choices = Vec::new();
    let mut indices = Vec::new();
    for option in list.children().filter(|node| node.has_tag_name("Option")) {
        let index = field(option, "Index")?.parse().ok()?;
        let name = field(option, "Id")?;
        if indices.contains(&index) || name.is_empty() {
            return None;
        }
        indices.push(index);
        choices.push(name.to_owned());
    }
    Some((indices, choices))
}

pub(crate) fn save(address: SocketAddrV4, settings: &[Setting]) -> Result<Vec<Setting>> {
    let agent = camera_agent(Duration::from_secs(10));
    save_with(settings, |query| read_command(&agent, address, query))
}

fn save_with(
    settings: &[Setting],
    mut send: impl FnMut(&str) -> Result<String>,
) -> Result<Vec<Setting>> {
    let current = read_settings(&mut send)?;
    let changes = pending_changes(settings, &current)?;
    if changes.is_empty() {
        return Ok(current);
    }
    apply_changes(&changes, &mut send)?;
    let actual = read_settings(&mut send).context("reading back settings before saving")?;
    confirm_changes(&actual, changes)?;
    let response = send("3021").context("saving camera settings")?;
    super::check_status(&response, "3021")?;
    Ok(actual)
}

fn apply_changes(
    changes: &BTreeMap<&str, u16>,
    send: &mut impl FnMut(&str) -> Result<String>,
) -> Result<()> {
    for (&command, value) in changes {
        let response = send(&format!("{command}&par={value}"))
            .with_context(|| format!("updating camera setting {command}"))?;
        super::check_status(&response, command)?;
    }
    Ok(())
}

fn confirm_changes(actual: &[Setting], changes: BTreeMap<&str, u16>) -> Result<()> {
    for (command, value) in changes {
        let reported = actual.iter().find(|item| item.command == command);
        ensure!(
            reported.map(|item| item.indices[item.selected]) == Some(value),
            "camera did not confirm setting {command}; did not save"
        );
    }
    Ok(())
}

fn pending_changes(
    settings: &[Setting],
    current: &[Setting],
) -> Result<BTreeMap<&'static str, u16>> {
    let mut changes = BTreeMap::new();
    for setting in settings.iter().filter(|s| s.selected != s.original) {
        let command = setting.command;
        let fresh = current
            .iter()
            .find(|item| item.command == command)
            .with_context(|| format!("setting {command} no longer available"))?;
        ensure!(
            setting.indices == fresh.indices
                && setting.choices == fresh.choices
                && setting.original == fresh.selected,
            "{} changed on the camera; reload settings",
            fresh.label
        );
        let &value = fresh
            .indices
            .get(setting.selected)
            .with_context(|| format!("invalid selection for {}", fresh.label))?;
        ensure!(
            changes.insert(command, value).is_none(),
            "duplicate change for {command}"
        );
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MENU: &str = "<LIST>
        <Item><Cmd>9003</Cmd><Name>Pir sensitivity</Name><MenuList>
            <Option><Index>0</Index><Id>High</Id></Option>
            <Option><Index>2</Index><Id>Low</Id></Option>
        </MenuList></Item>
        <Item><Cmd>2008</Cmd><Name>Date Stamp</Name><MenuList>
            <Option><Index>0</Index><Id>Off</Id></Option>
            <Option><Index>1</Index><Id>On</Id></Option>
        </MenuList></Item>
        <Item><Cmd>3010</Cmd><Name>Mode</Name><MenuList>
            <Option><Index>0</Index><Id>No</Id></Option>
            <Option><Index>1</Index><Id>Yes</Id></Option>
        </MenuList></Item></LIST>";
    const CURRENT: &str = "<Function><Cmd>3010</Cmd><Status>0</Status>
        <Cmd>2008</Cmd><Status>1</Status><Cmd>9003</Cmd><Status>2</Status></Function>";

    #[test]
    fn loads_only_safe_settings_by_command_and_option_index() {
        let settings = parse(MENU, CURRENT).unwrap();
        assert_eq!(settings.len(), 2);
        let pir = &settings[0];
        assert_eq!(pir.label, "Pir sensitivity");
        assert_eq!(pir.choices, ["High", "Low"]);
        assert_eq!((pir.selected, pir.original), (1, 1));
        assert_eq!(settings[1].label, "Date Stamp");
    }

    #[test]
    fn rejects_ambiguous_menu_commands() {
        let duplicate = MENU
            .replace("3010", "9003")
            .replace("Mode", "PIR sensitivity");
        assert!(parse(&duplicate, CURRENT).is_err());
    }

    #[test]
    fn unchanged_settings_do_not_write_or_persist() {
        let settings = parse(MENU, CURRENT).unwrap();
        save_with(&settings, |query| match query {
            MENU_QUERY => Ok(MENU.to_owned()),
            CURRENT_QUERY => Ok(CURRENT.to_owned()),
            _ => panic!("unexpected command: {query}"),
        })
        .unwrap();
    }

    const OK: &str = "<Function><Cmd>9003</Cmd><Status>0</Status></Function>";

    #[test]
    fn writes_only_changes_and_saves_after_verified_readback() {
        let before = CURRENT.replace("<Status>2", "<Status>0");
        let mut settings = parse(MENU, &before).unwrap();
        settings[0].selected = 1;
        let mut steps = [
            (MENU_QUERY, MENU),
            (CURRENT_QUERY, before.as_str()),
            ("9003&par=2", OK),
            (MENU_QUERY, MENU),
            (CURRENT_QUERY, CURRENT),
            (
                "3021",
                "<Function><Cmd>3021</Cmd><Status>0</Status></Function>",
            ),
        ]
        .into_iter();
        let saved = save_with(&settings, |query| {
            let (expected, response) = steps.next().unwrap();
            assert_eq!(query, expected);
            Ok(response.to_owned())
        })
        .unwrap();
        assert!(steps.next().is_none());
        assert_eq!((saved[0].selected, saved[0].original), (1, 1));
    }

    #[test]
    fn mismatch_prevents_persistence() {
        let mut settings = parse(MENU, CURRENT).unwrap();
        settings[0].selected = 0;
        let result = save_with(&settings, |query| {
            Ok(match query {
                MENU_QUERY => MENU,
                CURRENT_QUERY => CURRENT,
                "9003&par=0" => OK,
                _ => panic!("unexpected command: {query}"),
            }
            .to_owned())
        });
        assert!(result.unwrap_err().to_string().contains("did not save"));
    }

    #[test]
    fn validates_entire_batch_before_writing() {
        let mut settings = parse(MENU, CURRENT).unwrap();
        settings[0].selected = 0;
        settings[1].selected = 2;
        let result = save_with(&settings, |query| {
            Ok(match query {
                MENU_QUERY => MENU,
                CURRENT_QUERY => CURRENT,
                _ => panic!("unexpected command: {query}"),
            }
            .to_owned())
        });
        assert!(result.is_err());
    }
}
