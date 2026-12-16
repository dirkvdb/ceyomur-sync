use std::collections::BTreeMap;
use std::io::Write;
use std::net::SocketAddrV4;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use roxmltree::{Document, Node};
use tabled::builder::Builder;
use tabled::settings::{Modify, Style, Width, object::Columns};

use super::{camera_agent, field, read_command};

type ReadSection = fn(&mut Report, Node<'_, '_>) -> Result<()>;
const SECTIONS: [(&str, &str, ReadSection); 4] = [
    ("Supported commands", "3002", Report::read_commands),
    ("Firmware", "3012", Report::read_firmware),
    ("Current settings", "3014", Report::read_settings),
    ("Settings menu", "3031&str=all", Report::read_menu),
];

const BATTERY_COMMAND: &str = "3019";

const DIAGNOSTICS: [(&str, &str); 7] = [
    ("3015", "File listing"),
    ("3016", "Camera mode"),
    ("3017", "Remaining storage capacity"),
    (BATTERY_COMMAND, "Battery status"),
    ("3022", "Hardware capabilities"),
    ("3024", "SD card status"),
    ("3030", "Video modes"),
];

pub(super) fn log_battery_status(address: SocketAddrV4) {
    let agent = camera_agent(Duration::from_secs(10));
    match read_command(&agent, address, BATTERY_COMMAND)
        .and_then(|xml| diagnostic_value(&xml, BATTERY_COMMAND))
    {
        Ok(status) => log::info!("{status}"),
        Err(error) => log::warn!("Battery status unavailable: {error:#}"),
    }
}

pub fn dump(address: SocketAddrV4, output: &mut impl Write) -> Result<()> {
    let agent = camera_agent(Duration::from_secs(10));
    dump_with(output, |query| read_command(&agent, address, query))
}

fn dump_with(output: &mut impl Write, mut send: impl FnMut(&str) -> Result<String>) -> Result<()> {
    let mut report = Report::default();
    let mut failed = 0;
    for (label, query, read) in SECTIONS {
        let result = send(query).and_then(|xml| read_section(&xml, &mut report, read));
        if let Err(error) = result {
            log::error!("{label}: {error:#}");
            failed += 1;
        }
    }
    report.read_diagnostics(&mut send);
    writeln!(output, "{}", report.table())?;
    ensure!(
        failed == 0,
        "could not read {failed} camera info section(s)"
    );
    Ok(())
}

fn read_section(xml: &str, report: &mut Report, read: ReadSection) -> Result<()> {
    let document = Document::parse(xml).context("parsing XML response")?;
    read(report, document.root_element())
}

#[derive(Default)]
struct Report {
    commands: Vec<String>,
    firmware: Vec<String>,
    settings: BTreeMap<u16, Setting>,
    diagnostics: Vec<(String, String)>,
}

pub(super) fn supported_commands(root: Node<'_, '_>) -> Result<Vec<String>> {
    ensure!(
        root.has_tag_name("Function"),
        "expected a Function response"
    );
    ensure!(field(root, "Status").is_none(), "expected a command list");
    let commands = texts(root, "Cmd");
    ensure!(!commands.is_empty(), "empty command list");
    Ok(commands)
}

impl Report {
    fn read_commands(&mut self, root: Node<'_, '_>) -> Result<()> {
        self.commands = supported_commands(root)?;
        Ok(())
    }

    fn read_firmware(&mut self, root: Node<'_, '_>) -> Result<()> {
        let status = field(root, "Status").unwrap_or("missing");
        ensure!(status == "0", "firmware query returned status {status}");
        self.firmware = texts(root, "String");
        ensure!(!self.firmware.is_empty(), "empty firmware response");
        Ok(())
    }

    fn read_settings(&mut self, root: Node<'_, '_>) -> Result<()> {
        ensure!(
            root.has_tag_name("Function"),
            "expected a Function response"
        );
        for command in root.children().filter(|node| node.has_tag_name("Cmd")) {
            let id = command
                .text()
                .context("missing command ID")?
                .trim()
                .parse()?;
            let value = command
                .next_sibling_element()
                .filter(|node| node.has_tag_name("Status"))
                .and_then(|node| node.text())
                .with_context(|| format!("missing value for setting {id}"))?
                .trim();
            ensure!(id != 3014, "settings query returned status {value}");
            self.settings.entry(id).or_default().value = Some(value.to_owned());
        }
        ensure!(!self.settings.is_empty(), "empty settings response");
        Ok(())
    }

    fn read_menu(&mut self, root: Node<'_, '_>) -> Result<()> {
        ensure!(root.has_tag_name("LIST"), "expected a settings menu");
        for item in root.children().filter(|node| node.has_tag_name("Item")) {
            let id = field(item, "Cmd")
                .context("missing menu command ID")?
                .parse()?;
            let setting = self.settings.entry(id).or_default();
            setting.name = field(item, "Name").map(str::to_owned);
            setting.options = item
                .descendants()
                .filter(|node| node.has_tag_name("Option"))
                .filter_map(|option| {
                    Some((
                        field(option, "Index")?.to_owned(),
                        field(option, "Id")?.to_owned(),
                    ))
                })
                .collect();
        }
        Ok(())
    }

    fn read_diagnostics(&mut self, send: &mut impl FnMut(&str) -> Result<String>) {
        for (id, label) in DIAGNOSTICS {
            if !self.commands.iter().any(|command| command == id) {
                continue;
            }
            let item = format!("{id} {label}");
            let value = send(id).and_then(|xml| diagnostic_value(&xml, id));
            let value = value.unwrap_or_else(|error| {
                log::warn!("{item}: {error:#}");
                "Unavailable".to_owned()
            });
            self.diagnostics.push((item, value));
        }
    }

    fn table(&self) -> tabled::Table {
        let mut table = Builder::default();
        table.push_record(["Section", "Item", "Value", "Available options"]);
        if !self.firmware.is_empty() {
            table.push_record(["Firmware", "", &self.firmware.join("\n"), ""]);
        }
        if !self.commands.is_empty() {
            let ids = self
                .commands
                .chunks(7)
                .map(|ids| ids.join(", "))
                .collect::<Vec<_>>();
            table.push_record(["Supported commands", "", &ids.join("\n"), ""]);
        }
        for (id, setting) in &self.settings {
            table.push_record([
                "Setting",
                &setting.display_item(*id),
                &setting.display_value(*id),
                &setting.display_options(*id),
            ]);
        }
        for (item, value) in &self.diagnostics {
            table.push_record(["Diagnostic", item, value, ""]);
        }
        let mut table = table.build();
        table.with(Style::modern());
        table.with(Modify::new(Columns::new(2..3)).with(Width::wrap(48).keep_words(true)));
        table.with(Modify::new(Columns::new(3..4)).with(Width::wrap(38).keep_words(true)));
        table
    }
}

#[derive(Default)]
struct Setting {
    name: Option<String>,
    value: Option<String>,
    options: Vec<(String, String)>,
}

impl Setting {
    fn display_item(&self, id: u16) -> String {
        const FALLBACK_NAMES: &[(u16, &str)] = &[
            (2003, "Loop recording"),
            (2007, "Record audio"),
            (2008, "Date Stamp"),
            (3008, "Language"),
            (9001, "Mode"),
            (9002, "PIR interval"),
            (9003, "Pir sensitivity"),
            (9004, "Timelapse interval"),
            (9005, "IR LED"),
            (9006, "Monitoring Period"),
            (9007, "Sampling (valid in 'ON' mode)"),
            (9008, "Record Time (valid in 'ON' mode)"),
            (9009, "Date Format"),
            (9012, "Timelapse"),
            (9013, "Timer 1 Start"),
            (9014, "Timer 1 Stop"),
            (9015, "Timer 2 Start"),
            (9016, "Timer 2 Stop"),
            (9017, "Wifi-Off"),
        ];
        let name = self.name.as_deref().or_else(|| {
            FALLBACK_NAMES
                .iter()
                .find_map(|&(key, name)| (key == id).then_some(name))
        });
        match name {
            Some(name) => format!("{id} {name}"),
            None => id.to_string(),
        }
    }

    fn options(&self, id: u16) -> impl Iterator<Item = (&str, &str)> {
        type Options = &'static [(&'static str, &'static str)];
        const FALLBACK_OPTIONS: &[(u16, Options)] = &[
            (2008, &[("0", "Off"), ("1", "On")]),
            (
                3008,
                &[
                    ("0", "English"),
                    ("1", "Français"),
                    ("2", "Deutsch"),
                    ("3", "Polski"),
                    ("4", "Dansk"),
                    ("5", "Magyar"),
                    ("6", "Slovenščina"),
                    ("7", "Nederlands"),
                    ("8", "Español"),
                    ("9", "Português"),
                    ("10", "Italiano"),
                    ("11", "Česky"),
                    ("12", "Slovak"),
                    ("13", "简体中文"),
                    ("14", "日本語"),
                ],
            ),
            (
                9001,
                &[("0", "Photo"), ("1", "Video"), ("2", "Photo+Video")],
            ),
            (9003, &[("0", "High"), ("1", "Medium"), ("2", "Low")]),
            (
                9005,
                &[("0", "Auto"), ("1", "Med"), ("2", "Low"), ("3", "Off")],
            ),
            (9006, &[("0", "Off"), ("1", "On")]),
            (
                9007,
                &[
                    ("0", "1 Photo"),
                    ("1", "2 Photos"),
                    ("2", "3 Photos"),
                    ("3", "4 Photos"),
                    ("4", "5 Photos"),
                    ("5", "6 Photos"),
                    ("6", "7 Photos"),
                    ("7", "8 Photos"),
                    ("8", "9 Photos"),
                    ("9", "10 Photos"),
                ],
            ),
            (9009, &[("0", "12H"), ("1", "24H")]),
            (9012, &[("0", "Off"), ("1", "On")]),
            (
                9017,
                &[("0", "1 minute"), ("1", "2 minutes"), ("2", "3 minutes")],
            ),
        ];
        let fallback = if self.options.is_empty() {
            FALLBACK_OPTIONS
                .iter()
                .find_map(|&(key, options)| (key == id).then_some(options))
                .unwrap_or_default()
        } else {
            &[]
        };
        self.options
            .iter()
            .map(|(index, label)| (index.as_str(), label.as_str()))
            .chain(fallback.iter().copied())
    }

    fn display_value(&self, id: u16) -> String {
        let Some(value) = &self.value else {
            return "—".to_owned();
        };
        if matches!(id, 9002 | 9008)
            && let Ok(seconds) = value.parse::<u32>()
        {
            return format!("{:02}:{:02}", seconds / 60, seconds % 60);
        }
        if matches!(id, 9013..=9016)
            && let Ok(minutes) = value.parse::<u16>()
            && minutes < 24 * 60
        {
            return format!("{:02}:{:02}", minutes / 60, minutes % 60);
        }
        match self.options(id).find(|(index, _)| *index == value.as_str()) {
            Some((_, label)) => format!("{label} ({value})"),
            None => value.clone(),
        }
    }

    fn display_options(&self, id: u16) -> String {
        self.options(id)
            .map(|(index, label)| format!("{index}: {label}"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn diagnostic_value(xml: &str, id: &str) -> Result<String> {
    let document = Document::parse(xml).context("parsing XML response")?;
    let root = document.root_element();
    if id == "3015" {
        return file_count(root);
    }
    if let Some(command) = field(root, "Cmd") {
        ensure!(command == id, "unexpected response command {command}");
    }
    match id {
        "3017" => return free_space(root),
        BATTERY_COMMAND => return battery_level(root),
        _ => {}
    }
    // Field names, units, and the meaning of Status vary by command and firmware.
    let values: Vec<_> = root
        .descendants()
        .filter(|node| node.is_element() && node.first_element_child().is_none())
        .filter(|node| !node.has_tag_name("Cmd"))
        .filter_map(|node| {
            let value = node.text()?.trim();
            (!value.is_empty()).then(|| format!("{}: {value}", node.tag_name().name()))
        })
        .collect();
    ensure!(!values.is_empty(), "empty diagnostic response");
    Ok(values.join("\n"))
}

fn free_space(root: Node<'_, '_>) -> Result<String> {
    const BYTES_PER_GIB: f64 = 1_073_741_824.0;
    let bytes = field(root, "Value")
        .context("missing free-space value")?
        .parse::<u64>()
        .context("invalid free-space value")?;
    let gib = bytes as f64 / BYTES_PER_GIB;
    let free = format!("Free: {gib:.1} GiB");
    Ok(match field(root, "Status") {
        Some(status) => format!("{free}\nStatus: {status}"),
        None => free,
    })
}

fn battery_level(root: Node<'_, '_>) -> Result<String> {
    let value = field(root, "Value")
        .context("missing battery value")?
        .parse::<u8>()
        .context("invalid battery value")?;
    ensure!(value <= 100, "battery value out of range: {value}");
    Ok(format!("AA Battery {value}%"))
}

fn file_count(root: Node<'_, '_>) -> Result<String> {
    if let Some(status) = field(root, "Status") {
        ensure!(status == "0", "camera returned file-list status {status}");
    }
    let count = root
        .descendants()
        .filter(|node| node.has_tag_name("File"))
        .count();
    ensure!(
        count > 0 || root.has_tag_name("LIST"),
        "expected a file list"
    );
    Ok(format!("Files: {count}"))
}

fn texts(root: Node<'_, '_>, tag: &str) -> Vec<String> {
    root.children()
        .filter(|node| node.has_tag_name(tag))
        .filter_map(|node| node.text())
        .map(|text| text.trim().to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dump_only_queries_advertised_read_only_diagnostics() {
        let mut steps = [
            (
                "3002",
                "<Function><Cmd>3001</Cmd><Cmd>3010</Cmd><Cmd>3011</Cmd>\
                <Cmd>3013</Cmd><Cmd>3015</Cmd><Cmd>3016</Cmd><Cmd>3017</Cmd><Cmd>3018</Cmd>\
                <Cmd>3019</Cmd><Cmd>3021</Cmd><Cmd>3022</Cmd><Cmd>3023</Cmd><Cmd>3024</Cmd>\
                <Cmd>3028</Cmd><Cmd>3029</Cmd></Function>",
            ),
            (
                "3012",
                "<Function><Status>0</Status><String>v1</String></Function>",
            ),
            (
                "3014",
                "<Function><Cmd>3001</Cmd><Status>1</Status></Function>",
            ),
            ("3031&str=all", "<LIST/>"),
            ("3015", "<LIST><File><NAME>hidden.mp4</NAME></File></LIST>"),
            (
                "3016",
                "<Function><Cmd>3016</Cmd><Status>0</Status></Function>",
            ),
            (
                "3017",
                "<Function><Cmd>3017</Cmd><Status>1551368192</Status>\
                 <Value>31616139264</Value></Function>",
            ),
            (
                "3019",
                "<Function><Cmd>3019</Cmd><Status>45</Status><Value>45</Value></Function>",
            ),
            ("3022", "<Capabilities><Flag>42</Flag></Capabilities>"),
            ("3024", "not XML"),
        ]
        .into_iter();
        let mut output = Vec::new();
        dump_with(&mut output, |query| {
            let (expected, response) = steps.next().unwrap();
            assert_eq!(query, expected);
            Ok(response.to_owned())
        })
        .unwrap();
        assert!(steps.next().is_none());

        let table = String::from_utf8(output).unwrap();
        for value in [
            "Files: 1",
            "Status: 0",
            "Free: 29.4 GiB",
            "Status: 1551368192",
            "AA Battery 45%",
            "Flag: 42",
            "Unavailable",
        ] {
            assert!(table.contains(value), "missing {value} in report");
        }
        assert!(!table.contains("hidden.mp4"));
    }

    #[test]
    fn free_space_does_not_treat_status_as_available_bytes() {
        let xml = "<Function><Cmd>3017</Cmd><Status>1551368192</Status></Function>";
        assert!(diagnostic_value(xml, "3017").is_err());
    }

    #[test]
    fn battery_reading_does_not_treat_status_alone_as_a_charge_level() {
        let xml = "<Function><Cmd>3019</Cmd><Status>0</Status></Function>";
        assert!(diagnostic_value(xml, "3019").is_err());
    }

    #[test]
    fn battery_reading_shows_zero_percent_for_zero_value() {
        let xml = "<Function><Cmd>3019</Cmd><Value>0</Value></Function>";
        assert_eq!(diagnostic_value(xml, "3019").unwrap(), "AA Battery 0%");
    }

    #[test]
    fn battery_reading_rejects_values_above_100() {
        let xml = "<Function><Cmd>3019</Cmd><Value>101</Value></Function>";
        assert!(diagnostic_value(xml, "3019").is_err());
    }

    #[test]
    fn video_modes_preserve_firmware_reported_values() {
        let xml = "<LIST><Mode><Name>Video</Name><Index>0</Index></Mode></LIST>";
        assert_eq!(
            diagnostic_value(xml, "3030").unwrap(),
            "Name: Video\nIndex: 0"
        );
    }

    #[test]
    fn table_shows_timelapse_interval_as_reported() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>9004</Cmd><Status>120</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        assert!(
            table.lines().any(|line| {
                line.contains("9004 Timelapse interval") && line.contains("│ 120 ")
            })
        );
    }

    #[test]
    fn table_shows_monitoring_period_zero_as_off() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>9006</Cmd><Status>0</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        assert!(table.lines().any(|line| {
            line.contains("9006 Monitoring Period")
                && line.contains("Off (0)")
                && line.contains("0: Off, 1: On")
        }));
    }

    #[test]
    fn table_shows_timelapse_zero_as_off() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>9012</Cmd><Status>0</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        assert!(table.lines().any(|line| {
            line.contains("9012 Timelapse")
                && line.contains("Off (0)")
                && line.contains("0: Off, 1: On")
        }));
    }

    #[test]
    fn table_shows_ir_led_without_a_menu_entry() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>9005</Cmd><Status>3</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        assert!(table.lines().any(|line| {
            line.contains("9005 IR LED")
                && line.contains("Off (3)")
                && line.contains("0: Auto, 1: Med, 2: Low, 3: Off")
        }));
    }

    #[test]
    fn table_shows_mode_without_a_menu_entry() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>9001</Cmd><Status>1</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        assert!(table.lines().any(|line| {
            line.contains("9001 Mode")
                && line.contains("Video (1)")
                && line.contains("0: Photo, 1: Video, 2: Photo+Video")
        }));
    }

    #[test]
    fn table_shows_pir_sensitivity_without_a_menu_entry() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>9003</Cmd><Status>2</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        assert!(table.lines().any(|line| {
            line.contains("9003 Pir sensitivity")
                && line.contains("Low (2)")
                && line.contains("0: High, 1: Medium, 2: Low")
        }));
    }

    #[test]
    fn pir_sensitivity_prefers_options_reported_by_the_camera() {
        let setting = Setting {
            value: Some("2".to_owned()),
            options: vec![("2".to_owned(), "Custom".to_owned())],
            ..Setting::default()
        };
        assert_eq!(setting.display_options(9003), "2: Custom");
    }

    #[test]
    fn table_formats_timer_settings_as_times() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>9013</Cmd><Status>1320</Status>\
                   <Cmd>9014</Cmd><Status>360</Status>\
                   <Cmd>9015</Cmd><Status>0</Status>\
                   <Cmd>9016</Cmd><Status>0</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        for (item, time) in [
            ("9013 Timer 1 Start", "22:00"),
            ("9014 Timer 1 Stop", "06:00"),
            ("9015 Timer 2 Start", "00:00"),
            ("9016 Timer 2 Stop", "00:00"),
        ] {
            assert!(
                table
                    .lines()
                    .any(|line| line.contains(item) && line.contains(time))
            );
        }
    }

    #[test]
    fn timer_values_outside_the_day_are_not_formatted_as_times() {
        let setting = Setting {
            value: Some("1440".to_owned()),
            ..Setting::default()
        };
        assert_eq!(setting.display_value(9013), "1440");
    }

    #[test]
    fn table_labels_recording_settings_when_menu_has_no_names() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>2003</Cmd><Status>0</Status>\
                   <Cmd>2007</Cmd><Status>0</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        for item in ["2003 Loop recording", "2007 Record audio"] {
            assert!(
                table
                    .lines()
                    .any(|line| line.contains(item) && line.contains("│ 0 "))
            );
        }
    }

    #[test]
    fn table_shows_sampling_without_a_menu_entry() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>9007</Cmd><Status>8</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        assert!(table.lines().any(|line| {
            line.contains("9007 Sampling (valid in 'ON' mode)") && line.contains("9 Photos (8)")
        }));
        assert!(table.contains("0: 1 Photo, 1: 2 Photos"));
        assert!(table.contains("9: 10 Photos"));
    }

    #[test]
    fn table_shows_language_without_a_menu_entry() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>3008</Cmd><Status>7</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        assert!(
            table
                .lines()
                .any(|line| { line.contains("3008 Language") && line.contains("Nederlands (7)") })
        );
        assert_eq!(
            report.settings[&3008].display_options(3008),
            "0: English, 1: Français, 2: Deutsch, 3: Polski, 4: Dansk, 5: Magyar, \
             6: Slovenščina, 7: Nederlands, 8: Español, 9: Português, 10: Italiano, \
             11: Česky, 12: Slovak, 13: 简体中文, 14: 日本語"
        );
    }

    #[test]
    fn table_shows_wifi_off_without_a_menu_entry() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>9017</Cmd><Status>2</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        assert!(
            table
                .lines()
                .any(|line| { line.contains("9017 Wifi-Off") && line.contains("3 minutes (2)") })
        );
        assert_eq!(
            report.settings[&9017].display_options(9017),
            "0: 1 minute, 1: 2 minutes, 2: 3 minutes"
        );
    }

    #[test]
    fn table_shows_date_stamp_without_a_menu_entry() {
        for (value, label) in [("0", "Off (0)"), ("1", "On (1)")] {
            let mut report = Report::default();
            let xml = format!("<Function><Cmd>2008</Cmd><Status>{value}</Status></Function>");
            read_section(&xml, &mut report, Report::read_settings).unwrap();
            let table = report.table().to_string();
            assert!(table.lines().any(|line| {
                line.contains("2008 Date Stamp")
                    && line.contains(label)
                    && line.contains("0: Off, 1: On")
            }));
        }
    }

    #[test]
    fn table_shows_date_format_without_a_menu_entry() {
        for (value, label) in [("0", "12H (0)"), ("1", "24H (1)")] {
            let mut report = Report::default();
            let xml = format!("<Function><Cmd>9009</Cmd><Status>{value}</Status></Function>");
            read_section(&xml, &mut report, Report::read_settings).unwrap();
            let table = report.table().to_string();
            assert!(table.lines().any(|line| {
                line.contains("9009 Date Format")
                    && line.contains(label)
                    && line.contains("0: 12H, 1: 24H")
            }));
        }
    }

    #[test]
    fn table_shows_record_time_as_minutes_and_seconds() {
        let mut report = Report::default();
        let xml = "<Function><Cmd>9008</Cmd><Status>10</Status></Function>";
        read_section(xml, &mut report, Report::read_settings).unwrap();
        let table = report.table().to_string();
        assert!(table.lines().any(|line| {
            line.contains("9008 Record Time (valid in 'ON' mode)") && line.contains("│ 00:10 ")
        }));
    }

    #[test]
    fn table_matches_menu_options_to_current_values() {
        let mut report = Report::default();
        let settings = Document::parse(
            "<Function><Cmd>2002</Cmd><Status>1</Status><Cmd>9002</Cmd><Status>30</Status></Function>",
        )
        .unwrap();
        let menu = Document::parse(
            "<LIST><Item><Cmd>2002</Cmd><Name>Resolution</Name><MenuList>\
             <Option><Index>0</Index><Id>4K P30</Id></Option>\
             <Option><Index>1</Index><Id>2K P30</Id></Option>\
             </MenuList></Item></LIST>",
        )
        .unwrap();
        report.read_settings(settings.root_element()).unwrap();
        report.read_menu(menu.root_element()).unwrap();
        let table = report.table().to_string();
        assert!(table.starts_with('┌'));
        assert!(table.contains("2002 Resolution"));
        assert!(table.contains("2K P30 (1)"));
        assert!(table.contains("0: 4K P30"));
        assert!(
            table
                .lines()
                .any(|line| line.contains("9002 PIR interval") && line.contains("│ 00:30 "))
        );
    }
}
