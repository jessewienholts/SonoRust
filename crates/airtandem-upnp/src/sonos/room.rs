//! What a speaker is, what it's called, and stereo pairs.

use super::{TOPOLOGY, tags};
use crate::{Error, Renderer, Result, xml::Node};

const DEVICE: (&str, &str) = ("urn:schemas-upnp-org:service:DeviceProperties:1", "/DeviceProperties/Control");

/// What a speaker says about itself. What it doesn't say is empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct About {
    pub model: String,
    /// Such as `S31`. The same for speakers that can be a pair.
    pub model_number: String,
    /// As the Sonos app shows it.
    pub version: String,
    /// In full.
    pub build: String,
    pub serial_number: String,
}

/// How the speakers of one room work together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bond {
    Alone,
    /// Two speakers, one left and one right.
    Pair,
    /// Something else, such as a soundbar with surrounds or a pair with a sub.
    Other,
}

impl About {
    fn read(description: &[Node]) -> Self {
        // The speaker itself, and not the parts it has.
        let field = |name: &str| {
            let mut own = description.iter().filter(|n| n.path.len() == 3 && n.path[1] == "device");
            own.find(|n| n.name() == name).map(|n| n.text.trim().to_owned()).unwrap_or_default()
        };
        Self {
            model: field("modelName"),
            model_number: field("modelNumber"),
            version: field("displayVersion"),
            build: field("softwareVersion"),
            serial_number: field("serialNum"),
        }
    }
}

/// Finds the bond of a speaker in the topology.
fn bond_of(xml: &str, uuid: &str) -> Result<Bond> {
    let found = tags(xml)?
        .into_iter()
        .find(|(name, a)| name == "ZoneGroupMember" && a.get("UUID").is_some_and(|id| id == uuid));
    let (_, member) = found.ok_or_else(|| Error::Invalid("it isn't in its own system".into()))?;
    let map = |name: &str| member.get(name).map(String::as_str).unwrap_or_default();
    // Such as `RINCON_1:LF,LF;RINCON_2:RF,RF`.
    let channels = map("ChannelMapSet").split(';').filter_map(|part| part.split_once(':')).map(|(_, c)| c);
    Ok(match channels.collect::<Vec<_>>().as_slice() {
        [] if map("HTSatChanMapSet").is_empty() => Bond::Alone,
        ["LF,LF", "RF,RF"] | ["RF,RF", "LF,LF"] => Bond::Pair,
        _ => Bond::Other,
    })
}

impl Renderer {
    pub fn about(&self) -> Result<About> {
        Ok(About::read(&self.description()?))
    }

    pub fn bond(&self) -> Result<Bond> {
        let answer = self.send(&self.service_at(TOPOLOGY.0, TOPOLOGY.1)?, "GetZoneGroupState", "", &[])?;
        bond_of(answer.get("ZoneGroupState").map_or("", String::as_str), self.uuid())
    }

    /// Gives the room of this speaker another name.
    pub fn rename_room(&self, name: &str) -> Result<()> {
        let service = self.service_at(DEVICE.0, DEVICE.1)?;
        let now = self.send(&service, "GetZoneAttributes", "", &[])?;
        let same = |key: &str| now.get(key).cloned().unwrap_or_default();
        let args = [
            ("DesiredZoneName", name.to_owned()),
            ("DesiredIcon", same("CurrentIcon")),
            ("DesiredConfiguration", same("CurrentConfiguration")),
            ("DesiredTargetRoomName", same("CurrentTargetRoomName")),
        ];
        self.send(&service, "SetZoneAttributes", "", &args).map(drop)
    }

    /// Makes a stereo pair of this speaker, on the left, and `right`. The speakers don't check that
    /// they are the same model.
    pub fn make_pair(&self, right: &str) -> Result<()> {
        let map = format!("{}:LF,LF;{right}:RF,RF", self.uuid());
        self.send(&self.service_at(DEVICE.0, DEVICE.1)?, "AddBondedZones", "", &[("ChannelMapSet", map)]).map(drop)
    }

    /// Makes two rooms of the stereo pair this speaker is in.
    pub fn separate_pair(&self) -> Result<()> {
        let args = [("ChannelMapSet", String::new()), ("KeepGrouped", "0".to_owned())];
        self.send(&self.service_at(DEVICE.0, DEVICE.1)?, "RemoveBondedZones", "", &args).map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xml::elements;

    #[test]
    fn a_speaker_describes_itself_and_not_its_parts() {
        let xml = "<root><device><modelNumber>S31</modelNumber><modelName>Sonos Beam</modelName>\
            <displayVersion>27.7</displayVersion><deviceList><device><modelName>Media Server</modelName>\
            <serialNum>x</serialNum></device></deviceList></device></root>";
        let about = About::read(&elements(xml).unwrap());
        assert_eq!((about.model.as_str(), about.model_number.as_str()), ("Sonos Beam", "S31"));
        assert_eq!((about.version.as_str(), about.serial_number.as_str()), ("27.7", ""));
    }

    #[test]
    fn bonds_are_told_apart() {
        let xml = r#"<Z><ZoneGroupMember UUID="A"/><ZoneGroupMember UUID="B" ChannelMapSet="B:LF,LF;C:RF,RF"/>
            <ZoneGroupMember UUID="D" ChannelMapSet="D:LF,LF;E:RF,RF;F:SW,SW"/>
            <ZoneGroupMember UUID="G" HTSatChanMapSet="G:LF,RF;H:SW"/></Z>"#;
        let bonds = ["A", "B", "D", "G"].map(|id| bond_of(xml, id).unwrap());
        assert_eq!(bonds, [Bond::Alone, Bond::Pair, Bond::Other, Bond::Other]);
        assert!(bond_of(xml, "X").is_err());
    }
}
