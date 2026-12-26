//! Fluxer replaces whole permission fields. Refresh them on the serial
//! queue so a second edit cannot undo the first while the gateway catches up.

use super::*;

#[derive(Clone, Debug)]
pub(crate) enum Change {
    Role { guild: Id, role: Id, bit: u8, on: bool },
    Channel { chan: Id, who: Id, before: (u64, u64) },
    Joins(bool),
}

fn replace(bits: u64, bit: u8, on: bool) -> u64 {
    if on {
        bits | (1 << bit)
    } else {
        bits & !(1 << bit)
    }
}

fn current(c: &Channel, who: Id) -> (u64, u64) {
    c.permission_overwrites.iter().find(|o| o.id == who).map_or((0, 0), |o| (o.allow, o.deny))
}

impl Req {
    pub(crate) fn changing(mut self, change: Change) -> Self {
        self.change = Some(Box::new(change));
        self
    }

    pub(crate) fn overwrite(self, c: &Channel, who: Id) -> Self {
        self.changing(Change::Channel { chan: c.id, who, before: current(c, who) })
    }
}

impl Change {
    pub(super) fn send(self, mut r: Req, h: &crate::net::Http) -> Result<&'static str, String> {
        match self {
            Change::Role { guild, role, bit, on } => {
                let roles = h.get::<Vec<Role>>(&format!("/guilds/{guild}/roles"))?;
                let target = roles.iter().find(|r| r.id == role).ok_or("This role was deleted.")?;
                r.body["permissions"] = json!(replace(target.permissions, bit, on).to_string());
            }
            Change::Channel { chan, who, before } => {
                let c = h.get::<Channel>(&format!("/channels/{chan}"))?;
                if current(&c, who) != before {
                    return Err("Channel permissions changed. Check them and try again.".into());
                }
            }
            Change::Joins(suppress) => {
                let o = h.get::<crate::server::Overview>(&r.path)?;
                r.body["system_channel_flags"] = json!(replace(o.system_channel_flags, 0, suppress));
            }
        }
        let body = (!r.body.is_null()).then_some(r.body);
        h.call(r.method, &r.path, body).map(|_| r.done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_edits_keep_high_bits_and_detect_changed_overrides() {
        let bits = (1u64 << 56) | (1 << 54) | 1;
        for value in [json!(bits), json!(bits.to_string())] {
            let r: Role = serde_json::from_value(json!({"id":"42","permissions":value})).unwrap();
            assert_eq!(replace(r.permissions, 54, false).to_string(), "72057594037927937");
            assert_eq!(replace(r.permissions, 11, true), bits | 2048);
            let mut c: Channel = serde_json::from_value(json!({"id":"5",
                "permission_overwrites":[{"id":"42","allow":value,"deny":"2048"}]}))
            .unwrap();
            let req = req("DELETE", String::new(), Value::Null, "").overwrite(&c, 42);
            let Change::Channel { before, .. } = *req.change.unwrap() else { panic!() };
            assert_eq!(before, (bits, 2048));
            c.permission_overwrites[0].allow ^= 1 << 55;
            assert_ne!(before, current(&c, 42));
        }
    }
}
