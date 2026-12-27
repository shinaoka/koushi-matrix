//! Catalog text for timeline notices (#2749).
//!
//! Core projects state changes as structured [`TimelineNoticeI18nKey`] values
//! and caller data (the actor, the affected member, room names, topics), never
//! as prose for product UI rendering. The native client resolves those ids
//! through this table in every shipped language, and the shipping catalog
//! keeps only the remaining product chrome.
//!
//! Most sentences name the actor as their subject (`{sender}`); the two
//! generic membership lines name the affected member (`{value}`). The renderer
//! shows that name in bold and drops the leading copy, so the remaining text
//! continues the sentence in the active language.

use serde::{Deserialize, Serialize};

use crate::CatalogLocale;

macro_rules! timeline_notice_keys {
    ($( $variant:ident => $id:literal, )*) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
        pub enum TimelineNoticeI18nKey {
            $(
                #[serde(rename = $id)]
                $variant,
            )*
        }

        impl TimelineNoticeI18nKey {
            /// Every notice key, for catalog completeness tests.
            pub const ALL: &'static [Self] = &[$(Self::$variant,)*];

            /// The stable catalog id, also used on the wire.
            pub fn catalog_id(self) -> &'static str {
                match self {
                    $(Self::$variant => $id,)*
                }
            }

            /// The key for a stable catalog id, or `None` when it is not a
            /// timeline notice id.
            pub fn from_catalog_id(id: &str) -> Option<Self> {
                match id {
                    $($id => Some(Self::$variant),)*
                    _ => None,
                }
            }

            /// Whether this line reports a membership change.
            pub fn is_membership(self) -> bool {
                matches!(
                    self,
                    Self::MemberJoined
                        | Self::MemberLeft
                        | Self::MemberInvitationRejected
                        | Self::MemberKnocked
                        | Self::MemberKnockRetracted
                        | Self::MemberUpdated
                        | Self::MemberChanged
                        | Self::MemberInvited
                        | Self::MemberInvitationRevoked
                        | Self::MemberKnockAccepted
                        | Self::MemberKnockDenied
                        | Self::MemberKicked
                        | Self::MemberKickedAndBanned
                        | Self::MemberBanned
                        | Self::MemberUnbanned
                )
            }

            /// Whether the affected member (in `{value}`) is the sentence's
            /// subject instead of the event sender (`{sender}`).
            pub fn subject_is_value(self) -> bool {
                matches!(self, Self::MemberUpdated | Self::MemberChanged)
            }
        }
    };
}

timeline_notice_keys! {
    RoomCreate => "timeline.notice.roomCreate",
    RoomPowerLevels => "timeline.notice.roomPowerLevels",
    RoomGuestAccess => "timeline.notice.roomGuestAccess",
    RoomEncryption => "timeline.notice.roomEncryption",
    SpaceParent => "timeline.notice.spaceParent",
    RoomJoinRules => "timeline.notice.roomJoinRules",
    RoomHistoryVisibility => "timeline.notice.roomHistoryVisibility",
    RoomPinnedEvents => "timeline.notice.roomPinnedEvents",
    RoomPinnedEventPinned => "timeline.notice.roomPinnedEventPinned",
    RoomPinnedEventUnpinned => "timeline.notice.roomPinnedEventUnpinned",
    ProfileDisplayNameChanged => "timeline.notice.profileDisplayNameChanged",
    ProfileAvatarChanged => "timeline.notice.profileAvatarChanged",
    ProfileDisplayNameAndAvatarChanged => "timeline.notice.profileDisplayNameAndAvatarChanged",
    ProfileUpdated => "timeline.notice.profileUpdated",
    RoomNameSet => "timeline.notice.roomNameSet",
    RoomNameChanged => "timeline.notice.roomNameChanged",
    RoomNameRemoved => "timeline.notice.roomNameRemoved",
    RoomNameChangedGeneric => "timeline.notice.roomNameChangedGeneric",
    RoomTopicSet => "timeline.notice.roomTopicSet",
    RoomTopicChanged => "timeline.notice.roomTopicChanged",
    RoomTopicRemoved => "timeline.notice.roomTopicRemoved",
    RoomAvatarChanged => "timeline.notice.roomAvatarChanged",
    RoomAvatarRemoved => "timeline.notice.roomAvatarRemoved",
    RoomThirdPartyInvite => "timeline.notice.roomThirdPartyInvite",
    RoomUpgraded => "timeline.notice.roomUpgraded",
    MemberJoined => "timeline.notice.memberJoined",
    MemberLeft => "timeline.notice.memberLeft",
    MemberInvitationRejected => "timeline.notice.memberInvitationRejected",
    MemberKnocked => "timeline.notice.memberKnocked",
    MemberKnockRetracted => "timeline.notice.memberKnockRetracted",
    MemberUpdated => "timeline.notice.memberUpdated",
    MemberChanged => "timeline.notice.memberChanged",
    MemberInvited => "timeline.notice.memberInvited",
    MemberInvitationRevoked => "timeline.notice.memberInvitationRevoked",
    MemberKnockAccepted => "timeline.notice.memberKnockAccepted",
    MemberKnockDenied => "timeline.notice.memberKnockDenied",
    MemberKicked => "timeline.notice.memberKicked",
    MemberKickedAndBanned => "timeline.notice.memberKickedAndBanned",
    MemberBanned => "timeline.notice.memberBanned",
    MemberUnbanned => "timeline.notice.memberUnbanned",
    MalformedEvent => "timeline.notice.malformedEvent",
    UnsupportedMessage => "timeline.notice.unsupportedMessage",
    UnableToDecrypt => "timeline.notice.unableToDecrypt",
    Poll => "timeline.notice.poll",
    LiveLocation => "timeline.notice.liveLocation",
    Call => "timeline.notice.call",
}

/// Caller data interpolated into a timeline notice template.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TimelineNoticeValues<'a> {
    /// The person who acted (the event sender's display label).
    pub sender: &'a str,
    /// The affected member or user-authored value (topic, invite display name).
    pub value: &'a str,
    /// The room name before a rename.
    pub old_name: &'a str,
    /// The room name after a set or rename.
    pub new_name: &'a str,
}

/// The template for `key` in `locale`.
pub fn timeline_notice_template(locale: CatalogLocale, key: TimelineNoticeI18nKey) -> &'static str {
    use TimelineNoticeI18nKey as K;
    match key {
        K::RoomCreate => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} created the room",
            CatalogLocale::Ja => "{sender}がルームを作成しました",
            CatalogLocale::Ko => "{sender} 님이 방을 만들었습니다",
            CatalogLocale::ZhHans => "{sender} 创建了房间",
            CatalogLocale::ZhHant => "{sender} 建立了聊天室",
        },
        K::RoomPowerLevels => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} updated room permissions",
            CatalogLocale::Ja => "{sender}がルーム権限を更新しました",
            CatalogLocale::Ko => "{sender} 님이 방 권한을 업데이트했습니다",
            CatalogLocale::ZhHans => "{sender} 更新了房间权限",
            CatalogLocale::ZhHant => "{sender} 更新了聊天室權限",
        },
        K::RoomGuestAccess => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} updated guest access",
            CatalogLocale::Ja => "{sender}がゲストアクセスを更新しました",
            CatalogLocale::Ko => "{sender} 님이 게스트 접근을 업데이트했습니다",
            CatalogLocale::ZhHans => "{sender} 更新了访客访问权限",
            CatalogLocale::ZhHant => "{sender} 更新了訪客存取",
        },
        K::RoomEncryption => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} enabled room encryption",
            CatalogLocale::Ja => "{sender}がルームの暗号化を有効にしました",
            CatalogLocale::Ko => "{sender} 님이 방 암호화를 사용 설정했습니다",
            CatalogLocale::ZhHans => "{sender} 启用了房间加密",
            CatalogLocale::ZhHant => "{sender} 啟用了聊天室加密",
        },
        K::SpaceParent => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} updated the parent space",
            CatalogLocale::Ja => "{sender}が親スペースを更新しました",
            CatalogLocale::Ko => "{sender} 님이 상위 스페이스를 업데이트했습니다",
            CatalogLocale::ZhHans => "{sender} 更新了父空间",
            CatalogLocale::ZhHant => "{sender} 更新了上層空間",
        },
        K::RoomJoinRules => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} updated join rules",
            CatalogLocale::Ja => "{sender}が参加ルールを更新しました",
            CatalogLocale::Ko => "{sender} 님이 참가 규칙을 업데이트했습니다",
            CatalogLocale::ZhHans => "{sender} 更新了加入规则",
            CatalogLocale::ZhHant => "{sender} 更新了加入規則",
        },
        K::RoomHistoryVisibility => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} updated history visibility",
            CatalogLocale::Ja => "{sender}が履歴の表示範囲を更新しました",
            CatalogLocale::Ko => "{sender} 님이 기록 공개 범위를 업데이트했습니다",
            CatalogLocale::ZhHans => "{sender} 更新了历史记录可见性",
            CatalogLocale::ZhHant => "{sender} 更新了歷史紀錄可見度",
        },
        K::RoomPinnedEvents => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} updated pinned messages",
            CatalogLocale::Ja => "{sender}がピン留めメッセージを更新しました",
            CatalogLocale::Ko => "{sender} 님이 고정된 메시지를 업데이트했습니다",
            CatalogLocale::ZhHans => "{sender} 更新了置顶消息",
            CatalogLocale::ZhHant => "{sender} 更新了釘選的訊息",
        },
        K::RoomPinnedEventPinned => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} pinned a message",
            CatalogLocale::Ja => "{sender}がメッセージをピン留めしました",
            CatalogLocale::Ko => "{sender} 님이 메시지를 고정했습니다",
            CatalogLocale::ZhHans => "{sender} 置顶了消息",
            CatalogLocale::ZhHant => "{sender} 釘選了訊息",
        },
        K::RoomPinnedEventUnpinned => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} unpinned a message",
            CatalogLocale::Ja => "{sender}がメッセージのピン留めを解除しました",
            CatalogLocale::Ko => "{sender} 님이 메시지 고정을 해제했습니다",
            CatalogLocale::ZhHans => "{sender} 取消置顶了消息",
            CatalogLocale::ZhHant => "{sender} 取消釘選了訊息",
        },
        K::ProfileDisplayNameChanged => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} changed their display name",
            CatalogLocale::Ja => "{sender}が表示名を変更しました",
            CatalogLocale::Ko => "{sender} 님이 표시 이름을 변경했습니다",
            CatalogLocale::ZhHans => "{sender} 更改了显示名称",
            CatalogLocale::ZhHant => "{sender} 變更了顯示名稱",
        },
        K::ProfileAvatarChanged => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} changed their profile picture",
            CatalogLocale::Ja => "{sender}がプロフィール画像を変更しました",
            CatalogLocale::Ko => "{sender} 님이 프로필 사진을 변경했습니다",
            CatalogLocale::ZhHans => "{sender} 更改了头像",
            CatalogLocale::ZhHant => "{sender} 變更了個人頭像",
        },
        K::ProfileDisplayNameAndAvatarChanged => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => {
                "{sender} changed their display name and profile picture"
            }
            CatalogLocale::Ja => "{sender}が表示名とプロフィール画像を変更しました",
            CatalogLocale::Ko => "{sender} 님이 표시 이름과 프로필 사진을 변경했습니다",
            CatalogLocale::ZhHans => "{sender} 更改了显示名称和头像",
            CatalogLocale::ZhHant => "{sender} 變更了顯示名稱和個人頭像",
        },
        K::ProfileUpdated => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} updated their room profile",
            CatalogLocale::Ja => "{sender}がルーム内のプロフィールを更新しました",
            CatalogLocale::Ko => "{sender} 님이 방 프로필을 업데이트했습니다",
            CatalogLocale::ZhHans => "{sender} 更新了房间内的个人资料",
            CatalogLocale::ZhHant => "{sender} 更新了聊天室內的個人資料",
        },
        K::RoomNameSet => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} set the room name to {newName}",
            CatalogLocale::Ja => "{sender}がルーム名を「{newName}」に設定しました",
            CatalogLocale::Ko => "{sender} 님이 방 이름을 “{newName}”(으)로 설정했습니다",
            CatalogLocale::ZhHans => "{sender} 将房间名称设为 {newName}",
            CatalogLocale::ZhHant => "{sender} 將聊天室名稱設為 {newName}",
        },
        K::RoomNameChanged => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => {
                "{sender} changed the room name from {oldName} to {newName}"
            }
            CatalogLocale::Ja => "{sender}がルーム名を「{oldName}」から「{newName}」に変更しました",
            CatalogLocale::Ko => {
                "{sender} 님이 방 이름을 “{oldName}”에서 “{newName}”(으)로 변경했습니다"
            }
            CatalogLocale::ZhHans => "{sender} 将房间名称从 {oldName} 更改为 {newName}",
            CatalogLocale::ZhHant => "{sender} 將聊天室名稱從 {oldName} 變更為 {newName}",
        },
        K::RoomNameRemoved => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} removed the room name",
            CatalogLocale::Ja => "{sender}がルーム名を削除しました",
            CatalogLocale::Ko => "{sender} 님이 방 이름을 삭제했습니다",
            CatalogLocale::ZhHans => "{sender} 移除了房间名称",
            CatalogLocale::ZhHant => "{sender} 移除了聊天室名稱",
        },
        K::RoomNameChangedGeneric => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} changed the room name",
            CatalogLocale::Ja => "{sender}がルーム名を変更しました",
            CatalogLocale::Ko => "{sender} 님이 방 이름을 변경했습니다",
            CatalogLocale::ZhHans => "{sender} 更改了房间名称",
            CatalogLocale::ZhHant => "{sender} 變更了聊天室名稱",
        },
        K::RoomTopicSet => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} set the room topic to {value}",
            CatalogLocale::Ja => "{sender}がトピックを「{value}」に設定しました",
            CatalogLocale::Ko => "{sender} 님이 방 주제를 “{value}”(으)로 설정했습니다",
            CatalogLocale::ZhHans => "{sender} 将房间主题设为 {value}",
            CatalogLocale::ZhHant => "{sender} 將聊天室主題設為 {value}",
        },
        K::RoomTopicChanged => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => {
                "{sender} changed the room topic to {value}"
            }
            CatalogLocale::Ja => "{sender}がトピックを「{value}」に変更しました",
            CatalogLocale::Ko => "{sender} 님이 방 주제를 “{value}”(으)로 변경했습니다",
            CatalogLocale::ZhHans => "{sender} 将房间主题更改为 {value}",
            CatalogLocale::ZhHant => "{sender} 將聊天室主題變更為 {value}",
        },
        K::RoomTopicRemoved => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} removed the room topic",
            CatalogLocale::Ja => "{sender}がトピックを削除しました",
            CatalogLocale::Ko => "{sender} 님이 방 주제를 삭제했습니다",
            CatalogLocale::ZhHans => "{sender} 移除了房间主题",
            CatalogLocale::ZhHant => "{sender} 移除了聊天室主題",
        },
        K::RoomAvatarChanged => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} changed the room avatar",
            CatalogLocale::Ja => "{sender}がルームの画像を変更しました",
            CatalogLocale::Ko => "{sender} 님이 방 프로필 사진을 변경했습니다",
            CatalogLocale::ZhHans => "{sender} 更改了房间头像",
            CatalogLocale::ZhHant => "{sender} 變更了聊天室大頭貼",
        },
        K::RoomAvatarRemoved => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} removed the room avatar",
            CatalogLocale::Ja => "{sender}がルームの画像を削除しました",
            CatalogLocale::Ko => "{sender} 님이 방 프로필 사진을 삭제했습니다",
            CatalogLocale::ZhHans => "{sender} 移除了房间头像",
            CatalogLocale::ZhHant => "{sender} 移除了聊天室大頭貼",
        },
        K::RoomThirdPartyInvite => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} invited {value}",
            CatalogLocale::Ja => "{sender}が{value}を招待しました",
            CatalogLocale::Ko => "{sender} 님이 {value} 님을 초대했습니다",
            CatalogLocale::ZhHans => "{sender} 邀请了 {value}",
            CatalogLocale::ZhHant => "{sender} 邀請了 {value}",
        },
        K::RoomUpgraded => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} replaced this room",
            CatalogLocale::Ja => "{sender}がこのルームを新しいルームに置き換えました",
            CatalogLocale::Ko => "{sender} 님이 이 방을 새 방으로 대체했습니다",
            CatalogLocale::ZhHans => "{sender} 替换了此房间",
            CatalogLocale::ZhHant => "{sender} 取代了此聊天室",
        },
        K::MemberJoined => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} joined the room",
            CatalogLocale::Ja => "{sender}がルームに参加しました",
            CatalogLocale::Ko => "{sender} 님이 방에 참가했습니다",
            CatalogLocale::ZhHans => "{sender} 加入了房间",
            CatalogLocale::ZhHant => "{sender} 加入了聊天室",
        },
        K::MemberLeft => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} left the room",
            CatalogLocale::Ja => "{sender}がルームから退出しました",
            CatalogLocale::Ko => "{sender} 님이 방에서 나갔습니다",
            CatalogLocale::ZhHans => "{sender} 离开了房间",
            CatalogLocale::ZhHant => "{sender} 離開了聊天室",
        },
        K::MemberInvitationRejected => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} rejected the invite",
            CatalogLocale::Ja => "{sender}が招待を拒否しました",
            CatalogLocale::Ko => "{sender} 님이 초대를 거절했습니다",
            CatalogLocale::ZhHans => "{sender} 拒绝了邀请",
            CatalogLocale::ZhHant => "{sender} 拒絕了邀請",
        },
        K::MemberKnocked => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} knocked",
            CatalogLocale::Ja => "{sender}が参加をリクエストしました",
            CatalogLocale::Ko => "{sender} 님이 참가를 요청했습니다",
            CatalogLocale::ZhHans => "{sender} 请求加入房间",
            CatalogLocale::ZhHant => "{sender} 要求加入聊天室",
        },
        K::MemberKnockRetracted => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} retracted their knock",
            CatalogLocale::Ja => "{sender}が参加リクエストを取り下げました",
            CatalogLocale::Ko => "{sender} 님이 참가 요청을 철회했습니다",
            CatalogLocale::ZhHans => "{sender} 撤回了加入请求",
            CatalogLocale::ZhHant => "{sender} 撤回了加入要求",
        },
        K::MemberUpdated => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{value} had a membership update",
            CatalogLocale::Ja => "{value}がメンバーシップを更新しました",
            CatalogLocale::Ko => "{value} 님이 멤버십을 업데이트했습니다",
            CatalogLocale::ZhHans => "{value} 更新了成员身份",
            CatalogLocale::ZhHant => "{value} 更新了成員身分",
        },
        K::MemberChanged => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{value} had a membership change",
            CatalogLocale::Ja => "{value}がメンバーシップを変更しました",
            CatalogLocale::Ko => "{value} 님이 멤버십을 변경했습니다",
            CatalogLocale::ZhHans => "{value} 更改了成员身份",
            CatalogLocale::ZhHant => "{value} 變更了成員身分",
        },
        K::MemberInvited => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} invited {value}",
            CatalogLocale::Ja => "{sender}が{value}を招待しました",
            CatalogLocale::Ko => "{sender} 님이 {value} 님을 초대했습니다",
            CatalogLocale::ZhHans => "{sender} 邀请了 {value}",
            CatalogLocale::ZhHant => "{sender} 邀請了 {value}",
        },
        K::MemberInvitationRevoked => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} revoked {value}'s invite",
            CatalogLocale::Ja => "{sender}が{value}の招待を取り消しました",
            CatalogLocale::Ko => "{sender} 님이 {value} 님의 초대를 취소했습니다",
            CatalogLocale::ZhHans => "{sender} 撤销了对 {value} 的邀请",
            CatalogLocale::ZhHant => "{sender} 撤銷了對 {value} 的邀請",
        },
        K::MemberKnockAccepted => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => {
                "{sender} accepted {value}'s request to join"
            }
            CatalogLocale::Ja => "{sender}が{value}の参加リクエストを承認しました",
            CatalogLocale::Ko => "{sender} 님이 {value} 님의 참가 요청을 승인했습니다",
            CatalogLocale::ZhHans => "{sender} 批准了 {value} 的加入请求",
            CatalogLocale::ZhHant => "{sender} 核准了 {value} 的加入要求",
        },
        K::MemberKnockDenied => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => {
                "{sender} denied {value}'s request to join"
            }
            CatalogLocale::Ja => "{sender}が{value}の参加リクエストを拒否しました",
            CatalogLocale::Ko => "{sender} 님이 {value} 님의 참가 요청을 거절했습니다",
            CatalogLocale::ZhHans => "{sender} 拒绝了 {value} 的加入请求",
            CatalogLocale::ZhHant => "{sender} 拒絕了 {value} 的加入要求",
        },
        K::MemberKicked => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} removed {value} from the room",
            CatalogLocale::Ja => "{sender}が{value}をルームからキックしました",
            CatalogLocale::Ko => "{sender} 님이 {value} 님을 방에서 내보냈습니다",
            CatalogLocale::ZhHans => "{sender} 将 {value} 移出了房间",
            CatalogLocale::ZhHant => "{sender} 將 {value} 移出了聊天室",
        },
        K::MemberKickedAndBanned => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => {
                "{sender} kicked and banned {value} from the room"
            }
            CatalogLocale::Ja => "{sender}が{value}をキックしてBANしました",
            CatalogLocale::Ko => "{sender} 님이 {value} 님을 내보내고 차단했습니다",
            CatalogLocale::ZhHans => "{sender} 将 {value} 移出房间并封禁",
            CatalogLocale::ZhHant => "{sender} 將 {value} 移出聊天室並封鎖",
        },
        K::MemberBanned => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} banned {value} from the room",
            CatalogLocale::Ja => "{sender}が{value}をBANしました",
            CatalogLocale::Ko => "{sender} 님이 {value} 님을 차단했습니다",
            CatalogLocale::ZhHans => "{sender} 封禁了 {value}",
            CatalogLocale::ZhHant => "{sender} 封鎖了 {value}",
        },
        K::MemberUnbanned => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "{sender} unbanned {value}",
            CatalogLocale::Ja => "{sender}が{value}のBANを解除しました",
            CatalogLocale::Ko => "{sender} 님이 {value} 님의 차단을 해제했습니다",
            CatalogLocale::ZhHans => "{sender} 解除了对 {value} 的封禁",
            CatalogLocale::ZhHant => "{sender} 解除了對 {value} 的封鎖",
        },
        K::MalformedEvent => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "This event could not be read.",
            CatalogLocale::Ja => "このイベントを読み取れませんでした。",
            CatalogLocale::Ko => "이 이벤트를 읽을 수 없습니다.",
            CatalogLocale::ZhHans => "无法读取此事件。",
            CatalogLocale::ZhHant => "無法讀取此事件。",
        },
        K::UnsupportedMessage => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "This message cannot be displayed yet.",
            CatalogLocale::Ja => "このメッセージはまだ表示できません。",
            CatalogLocale::Ko => "이 메시지는 아직 표시할 수 없습니다.",
            CatalogLocale::ZhHans => "暂时无法显示此消息。",
            CatalogLocale::ZhHant => "目前尚無法顯示此訊息。",
        },
        K::UnableToDecrypt => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "Unable to decrypt message",
            CatalogLocale::Ja => "メッセージを復号できません",
            CatalogLocale::Ko => "메시지를 복호화할 수 없습니다",
            CatalogLocale::ZhHans => "无法解密消息",
            CatalogLocale::ZhHant => "無法解密訊息",
        },
        K::Poll => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => {
                "Poll (viewing and voting are not available yet)"
            }
            CatalogLocale::Ja => "投票（表示・回答にはまだ対応していません）",
            CatalogLocale::Ko => "투표(보기 및 투표 기능은 아직 지원되지 않음)",
            CatalogLocale::ZhHans => "投票（暂不支持查看和投票）",
            CatalogLocale::ZhHant => "投票（尚無法檢視及投票）",
        },
        K::LiveLocation => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "Live location (not available yet)",
            CatalogLocale::Ja => "リアルタイムの位置情報（まだ対応していません）",
            CatalogLocale::Ko => "실시간 위치(아직 지원되지 않음)",
            CatalogLocale::ZhHans => "实时位置（暂不支持）",
            CatalogLocale::ZhHant => "即時位置（尚無法使用）",
        },
        K::Call => match locale {
            CatalogLocale::En | CatalogLocale::Pseudo => "Call (not available in Koushi)",
            CatalogLocale::Ja => "通話（Koushi では対応していません）",
            CatalogLocale::Ko => "통화(Koushi에서 지원되지 않음)",
            CatalogLocale::ZhHans => "通话（Koushi 不支持）",
            CatalogLocale::ZhHant => "通話（Koushi 不支援）",
        },
    }
}

/// The template for a stable catalog id, when it is a timeline notice id.
pub fn timeline_notice_template_by_id(locale: CatalogLocale, id: &str) -> Option<&'static str> {
    let key = TimelineNoticeI18nKey::from_catalog_id(id)?;
    Some(timeline_notice_template(locale, key))
}

/// The notice sentence in `locale` with `values` filled in.
pub fn timeline_notice_text(
    locale: CatalogLocale,
    key: TimelineNoticeI18nKey,
    values: TimelineNoticeValues<'_>,
) -> String {
    fill(
        timeline_notice_template(locale, key),
        &[
            ("sender", values.sender),
            ("value", values.value),
            ("oldName", values.old_name),
            ("newName", values.new_name),
        ],
    )
}

fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let hit = after.find('}').and_then(|close| {
            let (_, value) = values.iter().find(|(name, _)| *name == &after[..close])?;
            Some((close, *value))
        });
        match hit {
            Some((close, value)) => {
                out.push_str(&rest[..open]);
                out.push_str(value);
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests;
