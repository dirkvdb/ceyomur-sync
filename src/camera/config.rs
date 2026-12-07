use std::net::SocketAddrV4;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use roxmltree::Document;

use super::{camera_agent, field, read_command};

const NAME_COMMAND: &str = "9010";
const MENU_QUERY: &str = "3031&str=all";
const SAVE_COMMAND: &str = "3021";

pub fn set_name(address: SocketAddrV4, name: &str) -> Result<()> {
    let agent = camera_agent(Duration::from_secs(10));
    rename(name, |query| read_command(&agent, address, query))
}

fn rename(name: &str, mut send: impl FnMut(&str) -> Result<String>) -> Result<()> {
    let menu = send(MENU_QUERY).context("reading the current camera name")?;
    if menu_name(&menu)? == name {
        return Ok(());
    }

    let encoded = utf8_percent_encode(name, NON_ALPHANUMERIC);
    let query = format!("{NAME_COMMAND}&str={encoded}");
    let response = send(&query).context("requesting the camera name change")?;
    check_status(&response, NAME_COMMAND)?;

    let menu = send(MENU_QUERY).context("reading back the camera name before saving")?;
    let actual = menu_name(&menu)?;
    ensure!(
        actual == name,
        "camera reports name {actual:?} instead of {name:?}; did not save"
    );

    let response = send(SAVE_COMMAND).context("saving the new name to the camera")?;
    check_status(&response, SAVE_COMMAND)
}

fn menu_name(xml: &str) -> Result<String> {
    let document = Document::parse(xml).context("parsing the settings menu")?;
    let root = document.root_element();
    ensure!(root.has_tag_name("LIST"), "expected a settings menu");
    let setting = root
        .children()
        .find(|item| item.has_tag_name("Item") && field(*item, "Cmd") == Some(NAME_COMMAND))
        .context("camera did not report a Camera Name setting")?;
    ensure!(
        field(setting, "Name") == Some("Camera Name"),
        "unexpected setting for command {NAME_COMMAND}"
    );
    setting
        .descendants()
        .find(|option| option.has_tag_name("Option") && field(*option, "Index") == Some("0"))
        .map(|option| field(option, "Id").unwrap_or_default().to_owned())
        .context("camera did not report its current name")
}

fn check_status(xml: &str, command: &str) -> Result<()> {
    let document = Document::parse(xml).context("parsing camera command response")?;
    let root = document.root_element();
    ensure!(
        root.has_tag_name("Function") && field(root, "Cmd") == Some(command),
        "unexpected response to command {command}"
    );
    let status = field(root, "Status").context("camera response is missing Status")?;
    ensure!(
        status == "0",
        "camera command {command} returned status {status}"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(name: &str) -> String {
        format!(
            "<LIST><Item><Cmd>9010</Cmd><Name>Camera Name</Name><MenuList>\
                 <Option><Index>0</Index><Id>{name}</Id></Option>\
                 </MenuList></Item></LIST>"
        )
    }

    fn status(command: u16) -> String {
        format!("<Function><Cmd>{command}</Cmd><Status>0</Status></Function>")
    }

    #[test]
    fn rename_encodes_the_name_and_saves_after_readback() {
        let mut steps = [
            (MENU_QUERY, menu("Old")),
            ("9010&str=New%20%26%20Name", status(9010)),
            (MENU_QUERY, menu("New &amp; Name")),
            (SAVE_COMMAND, status(3021)),
        ]
        .into_iter();
        rename("New & Name", |query| {
            let (expected, response) = steps.next().unwrap();
            assert_eq!(query, expected);
            Ok(response)
        })
        .unwrap();
        assert!(steps.next().is_none());
    }

    #[test]
    fn rename_does_not_save_when_the_readback_differs() {
        let mut steps = [menu("Old"), status(9010), menu("Old")].into_iter();
        let error = rename("New", |query| {
            assert_ne!(query, SAVE_COMMAND);
            Ok(steps.next().unwrap())
        })
        .unwrap_err();
        assert!(error.to_string().contains("did not save"));
    }
}
