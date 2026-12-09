use std::net::SocketAddrV4;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use jiff::ZonedDateTime;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use roxmltree::Document;

use super::{camera_agent, check_status, field, read_command};

const NAME_COMMAND: &str = "9010";
const MENU_QUERY: &str = "3031&str=all";
const SAVE_COMMAND: &str = "3021";
const DATE_COMMAND: &str = "3005";
const TIME_COMMAND: &str = "3006";

/// Set the camera's clock to this computer's local time, as the vendor app
/// does from the phone's. The time is read only now, once the camera is
/// reachable, so that waking it does not make the clock late.
pub fn set_date_time(address: SocketAddrV4) -> Result<()> {
    let agent = camera_agent(Duration::from_secs(10));
    let now = ZonedDateTime::now();
    log::info!(
        "Setting the camera clock to {}",
        now.strftime("%Y-%m-%d %H:%M:%S %Z")
    );
    set_clock(&now, |query| read_command(&agent, address, query))
}

fn set_clock(now: &ZonedDateTime, mut send: impl FnMut(&str) -> Result<String>) -> Result<()> {
    for (command, format, what) in [
        (DATE_COMMAND, "%Y-%m-%d", "date"),
        (TIME_COMMAND, "%H:%M:%S", "time"),
    ] {
        let response = send(&format!("{command}&str={}", now.strftime(format)))
            .with_context(|| format!("setting the camera {what}"))?;
        check_status(&response, command)?;
    }
    Ok(())
}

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
    fn clock_is_set_to_the_local_date_then_time() {
        let now = jiff::civil::date(2026, 12, 9)
            .at(7, 5, 3, 0)
            .to_zoned_datetime(jiff::tz::TimeZone::UTC)
            .unwrap();
        let mut steps = [
            ("3005&str=2026-12-09", status(3005)),
            ("3006&str=07:05:03", status(3006)),
        ]
        .into_iter();
        set_clock(&now, |query| {
            let (expected, response) = steps.next().unwrap();
            assert_eq!(query, expected);
            Ok(response)
        })
        .unwrap();
        assert!(steps.next().is_none());
    }

    #[test]
    fn clock_time_is_not_set_when_the_date_is_refused() {
        let now = ZonedDateTime::now();
        let error = set_clock(&now, |query| {
            assert!(
                query.starts_with("3005&str="),
                "unexpected command: {query}"
            );
            Ok("<Function><Cmd>3005</Cmd><Status>-1</Status></Function>".to_owned())
        })
        .unwrap_err();
        assert!(error.to_string().contains("returned status -1"));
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
