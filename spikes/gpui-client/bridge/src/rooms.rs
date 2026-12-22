//! Room creation helpers that are queries over Core's current snapshot, not
//! commands: the address Core would create, and the effective access tuple of
//! the create dialog. Both are Core's own functions; nothing is decided here.

use koushi_state::{
    CreateRoomAccessPreview, CreateRoomAccessPreviewInput, RoomAccessDraftScope, RoomAddressPreview,
};

use crate::Bridge;

impl Bridge {
    /// The address of an unsent room. `None` is the create session's default
    /// address, which exists once Core has opened that session's draft.
    pub fn preview_room_address(
        &self,
        alias_localpart: Option<&str>,
        create_session_id: u64,
    ) -> RoomAddressPreview {
        self.conn
            .preview_room_address(alias_localpart, create_session_id)
    }

    /// What Create would submit for the current draft, with its rejection.
    pub fn preview_create_room_access(
        &self,
        session_id: u64,
        input: CreateRoomAccessPreviewInput,
    ) -> CreateRoomAccessPreview {
        self.conn
            .preview_create_room_access(&RoomAccessDraftScope::Create { session_id }, input)
    }
}
