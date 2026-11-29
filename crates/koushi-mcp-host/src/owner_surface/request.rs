//! The closed request set of the owner surface, with the parameters of each.
//!
//! Every parameter struct refuses unknown fields, so `grants`, `account`,
//! `path`, a state namespace or a wake budget cannot be smuggled into a
//! request: they are `unknown_field`, not ignored. A method that is not listed
//! here is `not_in_owner_surface`.

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateParams {
    pub(super) slot_account: String,
    pub(super) template: String,
    pub(super) label: String,
    pub(super) senders: Vec<String>,
    pub(super) rooms: Vec<String>,
    #[serde(default)]
    pub(super) spaces: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetSendersParams {
    pub(super) profile_id: String,
    pub(super) senders: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetRoomsParams {
    pub(super) profile_id: String,
    pub(super) rooms: Vec<String>,
    #[serde(default)]
    pub(super) spaces: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct SetWakeParams {
    pub(super) profile_id: String,
    pub(super) room_id: String,
    pub(super) policy: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RevokeParams {
    pub(super) profile_id: String,
}

#[derive(Debug)]
pub(super) enum Request {
    Status,
    ProfileList,
    Create(CreateParams),
    SetSenders(SetSendersParams),
    SetRooms(SetRoomsParams),
    SetWake(SetWakeParams),
    Revoke(RevokeParams),
}

/// Why a listed method's parameters were not accepted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Rejected {
    /// Not a method of the owner surface.
    NotListed,
    /// A field the request does not list.
    UnknownField,
    /// Missing, mistyped or empty where a value is required.
    InvalidParams,
}

fn no_params(params: &Value) -> bool {
    params.is_null() || params.as_object().is_some_and(|o| o.is_empty())
}

fn parse<T: for<'de> Deserialize<'de>>(params: &Value) -> Result<T, Rejected> {
    serde_json::from_value::<T>(params.clone()).map_err(|error| {
        if error.to_string().contains("unknown field") {
            Rejected::UnknownField
        } else {
            Rejected::InvalidParams
        }
    })
}

impl Request {
    pub(super) fn parse(method: &str, params: &Value) -> Result<Self, Rejected> {
        match method {
            "status" | "profile/list" => {
                if !no_params(params) {
                    return Err(Rejected::UnknownField);
                }
                Ok(if method == "status" {
                    Self::Status
                } else {
                    Self::ProfileList
                })
            }
            "profile/create" => parse(params).map(Self::Create),
            "profile/set_senders" => parse(params).map(Self::SetSenders),
            "profile/set_rooms" => parse(params).map(Self::SetRooms),
            "profile/set_wake" => parse(params).map(Self::SetWake),
            "profile/revoke" => parse(params).map(Self::Revoke),
            _ => Err(Rejected::NotListed),
        }
    }

    pub(super) fn is_mutation(&self) -> bool {
        !matches!(self, Self::Status | Self::ProfileList)
    }
}
