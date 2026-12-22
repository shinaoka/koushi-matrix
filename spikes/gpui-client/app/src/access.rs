//! Who can join a room or space, in one icon and one word everywhere (#1327).
//! A padlock only ever means encryption. The condition is Core's projection;
//! nothing is inferred here.

use gpui_kit::{component::Icon, *};
use koushi_gpui_bridge::state::{RestrictedConditions, RoomJoinRule, RoomListItem, SpaceRailItem};

use crate::i18n::{t, tf};

pub struct Access {
    icon: &'static str,
    pub label: SharedString,
    /// What it means for people who want to join.
    pub description: SharedString,
}

impl Access {
    pub fn icon(&self) -> Icon {
        Icon::empty().path(self.icon)
    }

    pub fn of_room(room: &RoomListItem, direct: bool) -> Self {
        Self::new(
            room.access_join_rule,
            room.access_restricted_conditions,
            room.access_space_members_route.as_deref(),
            &room.access_allowed_room_names,
            direct,
        )
    }

    pub fn of_space(space: &SpaceRailItem) -> Self {
        Self::new(
            space.access_join_rule,
            space.access_restricted_conditions,
            space.access_space_members_route.as_deref(),
            &space.access_allowed_room_names,
            false,
        )
    }

    fn new(
        rule: Option<RoomJoinRule>,
        restricted: Option<RestrictedConditions>,
        route: Option<&str>,
        allowed: &[String],
        direct: bool,
    ) -> Self {
        use RoomJoinRule as Rule;
        // Only a verified membership-only route may name its space (#1220).
        let space = route
            .map(str::trim)
            .filter(|name| {
                !name.is_empty() && restricted == Some(RestrictedConditions::MembershipOnly)
            })
            .map(str::to_owned);
        let empty = restricted == Some(RestrictedConditions::ConfirmedEmpty);
        let plain = |icon, label, description| (icon, label, t(description));
        let named = |id: &str| {
            let mut text = t(id).to_string();
            if !allowed.is_empty() {
                text.push(' ');
                let rooms = allowed.join(&t("access.labelSeparator"));
                text.push_str(&tf("access.allowedRooms", &[("rooms", &rooms)]));
            }
            SharedString::from(text)
        };
        let (icon, label, description) = match rule {
            None => plain(
                "icons/loader-circle.svg",
                "access.checking",
                "access.checkingDescription",
            ),
            Some(Rule::Public) => plain(
                "icons/earth.svg",
                "access.public",
                "access.publicDescription",
            ),
            Some(Rule::Invite) => plain(
                "icons/user-round-plus.svg",
                "access.inviteOnly",
                if direct {
                    "access.inviteOnlyDmDescription"
                } else {
                    "access.inviteOnlyDescription"
                },
            ),
            Some(Rule::Restricted) => {
                let icon = "icons/users-round.svg";
                match space {
                    Some(space) => (
                        icon,
                        "access.spaceMembersCanJoin",
                        tf(
                            "access.spaceMembersCanJoinDescription",
                            &[("space", &space)],
                        ),
                    ),
                    None if empty => plain(
                        icon,
                        "access.conditionsApply",
                        "access.restrictedNoUsableConditionsDescription",
                    ),
                    None => (
                        icon,
                        "access.conditionsApply",
                        named("access.conditionsDescription"),
                    ),
                }
            }
            Some(Rule::Knock) => plain(
                "icons/hand.svg",
                "access.canRequest",
                "access.requestDescription",
            ),
            Some(Rule::KnockRestricted) => {
                let (icon, label) = ("icons/hand.svg", "access.knockRestrictedLabel");
                match space {
                    Some(space) => (
                        icon,
                        label,
                        tf(
                            "access.knockRestrictedSpaceDescription",
                            &[("space", &space)],
                        ),
                    ),
                    None if empty => plain(
                        icon,
                        label,
                        "access.restrictedNoUsableConditionsCanRequestDescription",
                    ),
                    None => (icon, label, named("access.knockRestrictedDescription")),
                }
            }
            Some(Rule::Private) => plain(
                "icons/circle-question-mark.svg",
                "access.privateReserved",
                "access.privateReservedDescription",
            ),
            Some(Rule::Unknown) => plain(
                "icons/circle-question-mark.svg",
                "access.unknown",
                "access.unknownDescription",
            ),
        };
        Self {
            icon,
            label: t(label),
            description,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn a_space_is_named_only_when_its_members_can_really_join() {
        let access = |restricted| {
            Access::new(
                Some(RoomJoinRule::Restricted),
                Some(restricted),
                Some("Research"),
                &[],
                false,
            )
        };
        let sure = access(RestrictedConditions::MembershipOnly);
        assert_eq!(sure.label, "Space members can join");
        assert!(sure.description.contains("Research"));
        let unsure = access(RestrictedConditions::MembershipPlusUnsupported);
        assert_eq!(unsure.label, "Conditions apply");
        assert!(!unsure.description.contains("Research"));
    }

    #[core::prelude::v1::test]
    fn an_unknown_condition_is_never_guessed() {
        let access = Access::new(None, None, None, &[], false);
        assert_eq!(access.label, t("access.checking"));
    }
}
