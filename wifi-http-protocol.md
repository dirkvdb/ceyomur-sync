# CY95 Wi-Fi HTTP protocol

The Ceyomur CY95 is controlled over HTTP on its own Wi-Fi hotspot. Wake the
hotspot and get its network name and password over Bluetooth first, as
described in [bluetooth-protocol.md](bluetooth-protocol.md).

## Requests

The camera is at `http://192.168.8.120` (port 80). Every command is an HTTP
GET:

```text
GET http://192.168.8.120/?custom=1&cmd=<command>
GET http://192.168.8.120/?custom=1&cmd=<command>&par=<number>
GET http://192.168.8.120/?custom=1&cmd=<command>&str=<text>
```

Percent-encode `str` values. Commands that change the camera are GETs too, so
send them deliberately.

## Responses

Responses are XML. Commands that perform an action reply with a `Function`
element naming the command and its status; `0` means success:

```xml
<Function><Cmd>9018</Cmd><Status>0</Status></Function>
```

Queries use the formats listed with each command below.

## Commands

| Request | Purpose |
| --- | --- |
| `cmd=3002` | Supported commands. |
| `cmd=3012` | Firmware information. |
| `cmd=3014` | Current settings. |
| `cmd=3031&str=all` | Settings menu, including the camera name. |
| `cmd=3015` | File list. |
| `cmd=3016` | Camera mode. |
| `cmd=3017` | Free space on the SD card. |
| `cmd=3019` | AA battery level. |
| `cmd=3022` | Hardware capabilities. |
| `cmd=3024` | SD card status. |
| `cmd=3030` | Video modes. |
| `cmd=3005&str=YYYY-MM-DD` | Set the date. |
| `cmd=3006&str=HH:MM:SS` | Set the time. |
| `cmd=9010&str=<name>` | Set the camera name. |
| `cmd=3021` | Save the settings. |
| `cmd=3010&par=1` | **Format the SD card**, erasing all files. |
| `cmd=9018` | Turn off the Wi-Fi hotspot. |

### Supported commands (`3002`)

A `Function` element with one `Cmd` per supported command and no `Status`:

```xml
<Function><Cmd>3001</Cmd><Cmd>3010</Cmd><Cmd>3015</Cmd>...</Function>
```

### Firmware information (`3012`)

`Status` `0` and one or more `String` elements with firmware details:

```xml
<Function><Cmd>3012</Cmd><Status>0</Status><String>...</String></Function>
```

A `String` that is a URL is the live view address; the CY95 reports none.

### Current settings (`3014`)

One `Cmd` per setting, each followed by a `Status` holding its current value:

```xml
<Function><Cmd>2003</Cmd><Status>1</Status><Cmd>9001</Cmd><Status>0</Status>...</Function>
```

A `Cmd` of `3014` itself means the query failed; its `Status` is the error.

### Settings menu (`3031&str=all`)

A `LIST` of `Item` elements. Each names a setting and its options; `Index` is
the value and `Id` its label:

```xml
<LIST>
  <Item>
    <Cmd>9003</Cmd><Name>Pir sensitivity</Name>
    <MenuList>
      <Option><Index>0</Index><Id>High</Id></Option>
      ...
    </MenuList>
  </Item>
</LIST>
```

The camera name is the `Id` of option `0` in the item with `Cmd` `9010` and
`Name` `Camera Name`.

### File list (`3015`)

A `LIST` of `File` elements; an optional `Status` is `0`:

```xml
<LIST>
  <File>
    <NAME>...</NAME>
    <FPATH>A:\DCIM\MOVIE\...</FPATH>
    <SIZE>...</SIZE>
    <TIME>...</TIME>
  </File>
</LIST>
```

`SIZE` is in bytes. To download a file, drop the drive prefix (`A:`) from
`FPATH`, turn backslashes into slashes and GET the result as a path, for
example `http://192.168.8.120/DCIM/MOVIE/<NAME>`. Without `FPATH`, files are
in `/DCIM/MOVIE/`.

### Playback thumbnails (`4001`)

Wildlife Cam (`com.jght.jgcam`, 1.1.3, build 26062503) constructs a preview URL in
`PlaybackActivity` by appending `?custom=1&cmd=4001` to the recording URL, **not**
the camera root. For example, `GET /DCIM/MOVIE/0001.MP4?custom=1&cmd=4001`.
JPEG names containing `A.JPG` use the image URL without the query. These are
client-side observations; response support may differ by camera firmware.

### Free space (`3017`) and battery (`3019`)

`Value` holds the reading:

```xml
<Function><Cmd>3017</Cmd><Status>...</Status><Value>31616139264</Value></Function>
<Function><Cmd>3019</Cmd><Status>45</Status><Value>45</Value></Function>
```

- `3017`: free space in bytes.
- `3019`: remaining AA battery charge in percent (0–100).

### Camera mode, hardware capabilities, SD card status and video modes

`3016`, `3022`, `3024` and `3030` reply with XML whose fields vary by
firmware; their values are reported as they are.

### Camera name (`9010`, `3021`)

Send the new name with `9010&str=<name>`, read it back from
`3031&str=all`, then save it with `3021`. Both commands reply with status
`0` on success.

### Date and time (`3005`, `3006`)

Send the local date with `3005&str=YYYY-MM-DD`, then the local time with
`3006&str=HH:MM:SS`. Both reply with status `0` on success.

### Turning off Wi-Fi (`9018`)

Replies with status `0`, then the hotspot goes off. Follow it with `GPIO2`
over Bluetooth (see [bluetooth-protocol.md](bluetooth-protocol.md)).

## Settings

Settings are reported by `3014` and described by `3031&str=all`. When the menu
gives no labels, these apply:

| ID | Setting | Values |
| --- | --- | --- |
| `2003` | Loop recording | |
| `2007` | Record audio | |
| `2008` | Date stamp | `0` off, `1` on |
| `3008` | Language | `0` English, `1` Français, `2` Deutsch, `3` Polski, `4` Dansk, `5` Magyar, `6` Slovenščina, `7` Nederlands, `8` Español, `9` Português, `10` Italiano, `11` Česky, `12` Slovak, `13` 简体中文, `14` 日本語 |
| `9001` | Mode | `0` photo, `1` video, `2` photo+video |
| `9002` | PIR interval | Seconds |
| `9003` | PIR sensitivity | `0` high, `1` medium, `2` low |
| `9004` | Timelapse interval | |
| `9005` | IR LED | `0` auto, `1` medium, `2` low, `3` off |
| `9006` | Monitoring period | `0` off, `1` on |
| `9007` | Sampling (in ON mode) | `0`–`9`: 1–10 photos |
| `9008` | Record time (in ON mode) | Seconds |
| `9009` | Date format | `0` 12H, `1` 24H |
| `9010` | Camera name | Set with `str` (see above) |
| `9012` | Timelapse | `0` off, `1` on |
| `9013`, `9014` | Timer 1 start, stop | Minutes after midnight |
| `9015`, `9016` | Timer 2 start, stop | Minutes after midnight |
| `9017` | Wi-Fi off | `0` 1 minute, `1` 2 minutes, `2` 3 minutes |

## Live view

The live view is an MJPEG stream served as HTTP multipart at
`http://192.168.8.120:8192`: 768×432, without timestamps. It is available as
soon as the camera's Wi-Fi is joined. The first frame may arrive incomplete.
