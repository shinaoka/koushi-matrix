//! Platform-independent rules for the three local notification switches.

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Status {
    Allowed,
    Denied,
    Undecided,
    #[default]
    Unknown,
}

#[derive(Clone, Copy, Default)]
pub struct Permission {
    pub status: Status,
    /// Banner, sound and badge, respectively. None means not readable/supported.
    pub items: [Option<bool>; 3],
}

pub const CONSEQUENCES: [&str; 3] = [
    "settings.notificationOsBannerBlocked",
    "settings.notificationOsSoundBlocked",
    "settings.notificationOsBadgeBlocked",
];

impl Permission {
    pub fn blocked(self, i: usize) -> bool {
        self.status == Status::Denied
            || (self.status == Status::Allowed && self.items[i] == Some(false))
    }
}

#[derive(Default)]
pub struct Reminder {
    pub not_now: bool,
    pub suppressed: u8,
}

impl Reminder {
    pub fn observe(&mut self, permission: Permission) {
        if permission.status == Status::Allowed {
            for (i, item) in permission.items.into_iter().enumerate() {
                if item == Some(true) {
                    self.suppressed &= !(1 << i);
                }
            }
        }
    }

    pub fn suppress(&mut self, missing: [bool; 3]) {
        for (i, item) in missing.into_iter().enumerate() {
            if item {
                self.suppressed |= 1 << i;
            }
        }
    }

    pub fn missing(&self, permission: Permission, enabled: [bool; 3]) -> [bool; 3] {
        std::array::from_fn(|i| {
            !self.not_now && enabled[i] && self.suppressed & (1 << i) == 0 && permission.blocked(i)
        })
    }
}

#[cfg(test)]
#[path = "notification_permission_tests.rs"]
mod tests;
