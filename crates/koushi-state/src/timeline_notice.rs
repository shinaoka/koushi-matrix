//! Catalog text for timeline notices (#2749).
//!
//! Core projects state changes as structured [`TimelineNoticeI18nKey`] values
//! and caller data (the actor, the affected member, room names, topics), never
//! as prose for product UI rendering. The native client resolves those ids
//! through this table in every shipped language, and the shipping catalog
//! keeps only the remaining product chrome.
//!
//! Every sentence names the actor as its subject (`{sender}`). The renderer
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

/// The languages this table carries. Pseudo renders as English.
#[derive(Clone, Copy)]
enum Lang {
    En,
    Ja,
    Ko,
    ZhHans,
    ZhHant,
}

fn lang(locale: CatalogLocale) -> Lang {
    match locale {
        CatalogLocale::En | CatalogLocale::Pseudo => Lang::En,
        CatalogLocale::Ja => Lang::Ja,
        CatalogLocale::Ko => Lang::Ko,
        CatalogLocale::ZhHans => Lang::ZhHans,
        CatalogLocale::ZhHant => Lang::ZhHant,
    }
}

/// The template for `key` in `locale`.
pub fn timeline_notice_template(locale: CatalogLocale, key: TimelineNoticeI18nKey) -> &'static str {
    use TimelineNoticeI18nKey as K;
    match key {
        K::RoomCreate => match lang(locale) {
            Lang::En => "{sender} created the room",
            Lang::Ja => "{sender}がルームを作成しました",
            Lang::Ko => "{sender} 님이 방을 만들었습니다",
            Lang::ZhHans => "{sender} 创建了房间",
            Lang::ZhHant => "{sender} 建立了聊天室",
        },
        K::RoomPowerLevels => match lang(locale) {
            Lang::En => "{sender} updated room permissions",
            Lang::Ja => "{sender}がルーム権限を更新しました",
            Lang::Ko => "{sender} 님이 방 권한을 업데이트했습니다",
            Lang::ZhHans => "{sender} 更新了房间权限",
            Lang::ZhHant => "{sender} 更新了聊天室權限",
        },
        K::RoomGuestAccess => match lang(locale) {
            Lang::En => "{sender} updated guest access",
            Lang::Ja => "{sender}がゲストアクセスを更新しました",
            Lang::Ko => "{sender} 님이 게스트 접근을 업데이트했습니다",
            Lang::ZhHans => "{sender} 更新了访客访问权限",
            Lang::ZhHant => "{sender} 更新了訪客存取",
        },
        K::RoomEncryption => match lang(locale) {
            Lang::En => "{sender} enabled room encryption",
            Lang::Ja => "{sender}がルームの暗号化を有効にしました",
            Lang::Ko => "{sender} 님이 방 암호화를 사용 설정했습니다",
            Lang::ZhHans => "{sender} 启用了房间加密",
            Lang::ZhHant => "{sender} 啟用了聊天室加密",
        },
        K::SpaceParent => match lang(locale) {
            Lang::En => "{sender} updated the parent space",
            Lang::Ja => "{sender}が親スペースを更新しました",
            Lang::Ko => "{sender} 님이 상위 스페이스를 업데이트했습니다",
            Lang::ZhHans => "{sender} 更新了父空间",
            Lang::ZhHant => "{sender} 更新了上層空間",
        },
        K::RoomJoinRules => match lang(locale) {
            Lang::En => "{sender} updated join rules",
            Lang::Ja => "{sender}が参加ルールを更新しました",
            Lang::Ko => "{sender} 님이 참가 규칙을 업데이트했습니다",
            Lang::ZhHans => "{sender} 更新了加入规则",
            Lang::ZhHant => "{sender} 更新了加入規則",
        },
        K::RoomHistoryVisibility => match lang(locale) {
            Lang::En => "{sender} updated history visibility",
            Lang::Ja => "{sender}が履歴の表示範囲を更新しました",
            Lang::Ko => "{sender} 님이 기록 공개 범위를 업데이트했습니다",
            Lang::ZhHans => "{sender} 更新了历史记录可见性",
            Lang::ZhHant => "{sender} 更新了歷史紀錄可見度",
        },
        K::RoomPinnedEvents => match lang(locale) {
            Lang::En => "{sender} updated pinned messages",
            Lang::Ja => "{sender}がピン留めメッセージを更新しました",
            Lang::Ko => "{sender} 님이 고정된 메시지를 업데이트했습니다",
            Lang::ZhHans => "{sender} 更新了置顶消息",
            Lang::ZhHant => "{sender} 更新了釘選的訊息",
        },
        K::RoomPinnedEventPinned => match lang(locale) {
            Lang::En => "{sender} pinned a message",
            Lang::Ja => "{sender}がメッセージをピン留めしました",
            Lang::Ko => "{sender} 님이 메시지를 고정했습니다",
            Lang::ZhHans => "{sender} 置顶了消息",
            Lang::ZhHant => "{sender} 釘選了訊息",
        },
        K::RoomPinnedEventUnpinned => match lang(locale) {
            Lang::En => "{sender} unpinned a message",
            Lang::Ja => "{sender}がメッセージのピン留めを解除しました",
            Lang::Ko => "{sender} 님이 메시지 고정을 해제했습니다",
            Lang::ZhHans => "{sender} 取消置顶了消息",
            Lang::ZhHant => "{sender} 取消釘選了訊息",
        },
        K::ProfileDisplayNameChanged => match lang(locale) {
            Lang::En => "{sender} changed their display name",
            Lang::Ja => "{sender}が表示名を変更しました",
            Lang::Ko => "{sender} 님이 표시 이름을 변경했습니다",
            Lang::ZhHans => "{sender} 更改了显示名称",
            Lang::ZhHant => "{sender} 變更了顯示名稱",
        },
        K::ProfileAvatarChanged => match lang(locale) {
            Lang::En => "{sender} changed their profile picture",
            Lang::Ja => "{sender}がプロフィール画像を変更しました",
            Lang::Ko => "{sender} 님이 프로필 사진을 변경했습니다",
            Lang::ZhHans => "{sender} 更改了头像",
            Lang::ZhHant => "{sender} 變更了個人頭像",
        },
        K::ProfileDisplayNameAndAvatarChanged => match lang(locale) {
            Lang::En => "{sender} changed their display name and profile picture",
            Lang::Ja => "{sender}が表示名とプロフィール画像を変更しました",
            Lang::Ko => "{sender} 님이 표시 이름과 프로필 사진을 변경했습니다",
            Lang::ZhHans => "{sender} 更改了显示名称和头像",
            Lang::ZhHant => "{sender} 變更了顯示名稱和個人頭像",
        },
        K::ProfileUpdated => match lang(locale) {
            Lang::En => "{sender} updated their room profile",
            Lang::Ja => "{sender}がルーム内のプロフィールを更新しました",
            Lang::Ko => "{sender} 님이 방 프로필을 업데이트했습니다",
            Lang::ZhHans => "{sender} 更新了房间内的个人资料",
            Lang::ZhHant => "{sender} 更新了聊天室內的個人資料",
        },
        K::RoomNameSet => match lang(locale) {
            Lang::En => "{sender} set the room name to {newName}",
            Lang::Ja => "{sender}がルーム名を「{newName}」に設定しました",
            Lang::Ko => "{sender} 님이 방 이름을 “{newName}”(으)로 설정했습니다",
            Lang::ZhHans => "{sender} 将房间名称设为 {newName}",
            Lang::ZhHant => "{sender} 將聊天室名稱設為 {newName}",
        },
        K::RoomNameChanged => match lang(locale) {
            Lang::En => "{sender} changed the room name from {oldName} to {newName}",
            Lang::Ja => "{sender}がルーム名を「{oldName}」から「{newName}」に変更しました",
            Lang::Ko => "{sender} 님이 방 이름을 “{oldName}”에서 “{newName}”(으)로 변경했습니다",
            Lang::ZhHans => "{sender} 将房间名称从 {oldName} 更改为 {newName}",
            Lang::ZhHant => "{sender} 將聊天室名稱從 {oldName} 變更為 {newName}",
        },
        K::RoomNameRemoved => match lang(locale) {
            Lang::En => "{sender} removed the room name",
            Lang::Ja => "{sender}がルーム名を削除しました",
            Lang::Ko => "{sender} 님이 방 이름을 삭제했습니다",
            Lang::ZhHans => "{sender} 移除了房间名称",
            Lang::ZhHant => "{sender} 移除了聊天室名稱",
        },
        K::RoomNameChangedGeneric => match lang(locale) {
            Lang::En => "{sender} changed the room name",
            Lang::Ja => "{sender}がルーム名を変更しました",
            Lang::Ko => "{sender} 님이 방 이름을 변경했습니다",
            Lang::ZhHans => "{sender} 更改了房间名称",
            Lang::ZhHant => "{sender} 變更了聊天室名稱",
        },
        K::RoomTopicSet => match lang(locale) {
            Lang::En => "{sender} set the room topic to {value}",
            Lang::Ja => "{sender}がトピックを「{value}」に設定しました",
            Lang::Ko => "{sender} 님이 방 주제를 “{value}”(으)로 설정했습니다",
            Lang::ZhHans => "{sender} 将房间主题设为 {value}",
            Lang::ZhHant => "{sender} 將聊天室主題設為 {value}",
        },
        K::RoomTopicChanged => match lang(locale) {
            Lang::En => "{sender} changed the room topic to {value}",
            Lang::Ja => "{sender}がトピックを「{value}」に変更しました",
            Lang::Ko => "{sender} 님이 방 주제를 “{value}”(으)로 변경했습니다",
            Lang::ZhHans => "{sender} 将房间主题更改为 {value}",
            Lang::ZhHant => "{sender} 將聊天室主題變更為 {value}",
        },
        K::RoomTopicRemoved => match lang(locale) {
            Lang::En => "{sender} removed the room topic",
            Lang::Ja => "{sender}がトピックを削除しました",
            Lang::Ko => "{sender} 님이 방 주제를 삭제했습니다",
            Lang::ZhHans => "{sender} 移除了房间主题",
            Lang::ZhHant => "{sender} 移除了聊天室主題",
        },
        K::RoomAvatarChanged => match lang(locale) {
            Lang::En => "{sender} changed the room avatar",
            Lang::Ja => "{sender}がルームの画像を変更しました",
            Lang::Ko => "{sender} 님이 방 프로필 사진을 변경했습니다",
            Lang::ZhHans => "{sender} 更改了房间头像",
            Lang::ZhHant => "{sender} 變更了聊天室大頭貼",
        },
        K::RoomAvatarRemoved => match lang(locale) {
            Lang::En => "{sender} removed the room avatar",
            Lang::Ja => "{sender}がルームの画像を削除しました",
            Lang::Ko => "{sender} 님이 방 프로필 사진을 삭제했습니다",
            Lang::ZhHans => "{sender} 移除了房间头像",
            Lang::ZhHant => "{sender} 移除了聊天室大頭貼",
        },
        K::RoomThirdPartyInvite => match lang(locale) {
            Lang::En => "{sender} invited {value}",
            Lang::Ja => "{sender}が{value}を招待しました",
            Lang::Ko => "{sender} 님이 {value} 님을 초대했습니다",
            Lang::ZhHans => "{sender} 邀请了 {value}",
            Lang::ZhHant => "{sender} 邀請了 {value}",
        },
        K::RoomUpgraded => match lang(locale) {
            Lang::En => "{sender} replaced this room",
            Lang::Ja => "{sender}がこのルームを新しいルームに置き換えました",
            Lang::Ko => "{sender} 님이 이 방을 새 방으로 대체했습니다",
            Lang::ZhHans => "{sender} 替换了此房间",
            Lang::ZhHant => "{sender} 取代了此聊天室",
        },
        K::MemberJoined => match lang(locale) {
            Lang::En => "{sender} joined the room",
            Lang::Ja => "{sender}がルームに参加しました",
            Lang::Ko => "{sender} 님이 방에 참가했습니다",
            Lang::ZhHans => "{sender} 加入了房间",
            Lang::ZhHant => "{sender} 加入了聊天室",
        },
        K::MemberLeft => match lang(locale) {
            Lang::En => "{sender} left the room",
            Lang::Ja => "{sender}がルームから退出しました",
            Lang::Ko => "{sender} 님이 방에서 나갔습니다",
            Lang::ZhHans => "{sender} 离开了房间",
            Lang::ZhHant => "{sender} 離開了聊天室",
        },
        K::MemberInvitationRejected => match lang(locale) {
            Lang::En => "{sender} rejected the invite",
            Lang::Ja => "{sender}が招待を拒否しました",
            Lang::Ko => "{sender} 님이 초대를 거절했습니다",
            Lang::ZhHans => "{sender} 拒绝了邀请",
            Lang::ZhHant => "{sender} 拒絕了邀請",
        },
        K::MemberKnocked => match lang(locale) {
            Lang::En => "{sender} knocked",
            Lang::Ja => "{sender}が参加をリクエストしました",
            Lang::Ko => "{sender} 님이 참가를 요청했습니다",
            Lang::ZhHans => "{sender} 请求加入房间",
            Lang::ZhHant => "{sender} 要求加入聊天室",
        },
        K::MemberKnockRetracted => match lang(locale) {
            Lang::En => "{sender} retracted their knock",
            Lang::Ja => "{sender}が参加リクエストを取り下げました",
            Lang::Ko => "{sender} 님이 참가 요청을 철회했습니다",
            Lang::ZhHans => "{sender} 撤回了加入请求",
            Lang::ZhHant => "{sender} 撤回了加入要求",
        },
        K::MemberUpdated => match lang(locale) {
            Lang::En => "{sender} had a membership update",
            Lang::Ja => "{sender}がメンバーシップを更新しました",
            Lang::Ko => "{sender} 님이 멤버십을 업데이트했습니다",
            Lang::ZhHans => "{sender} 更新了成员身份",
            Lang::ZhHant => "{sender} 更新了成員身分",
        },
        K::MemberChanged => match lang(locale) {
            Lang::En => "{sender} had a membership change",
            Lang::Ja => "{sender}がメンバーシップを変更しました",
            Lang::Ko => "{sender} 님이 멤버십을 변경했습니다",
            Lang::ZhHans => "{sender} 更改了成员身份",
            Lang::ZhHant => "{sender} 變更了成員身分",
        },
        K::MemberInvited => match lang(locale) {
            Lang::En => "{sender} invited {value}",
            Lang::Ja => "{sender}が{value}を招待しました",
            Lang::Ko => "{sender} 님이 {value} 님을 초대했습니다",
            Lang::ZhHans => "{sender} 邀请了 {value}",
            Lang::ZhHant => "{sender} 邀請了 {value}",
        },
        K::MemberInvitationRevoked => match lang(locale) {
            Lang::En => "{sender} revoked {value}'s invite",
            Lang::Ja => "{sender}が{value}の招待を取り消しました",
            Lang::Ko => "{sender} 님이 {value} 님의 초대를 취소했습니다",
            Lang::ZhHans => "{sender} 撤销了对 {value} 的邀请",
            Lang::ZhHant => "{sender} 撤銷了對 {value} 的邀請",
        },
        K::MemberKnockAccepted => match lang(locale) {
            Lang::En => "{sender} accepted {value}'s request to join",
            Lang::Ja => "{sender}が{value}の参加リクエストを承認しました",
            Lang::Ko => "{sender} 님이 {value} 님의 참가 요청을 승인했습니다",
            Lang::ZhHans => "{sender} 批准了 {value} 的加入请求",
            Lang::ZhHant => "{sender} 核准了 {value} 的加入要求",
        },
        K::MemberKnockDenied => match lang(locale) {
            Lang::En => "{sender} denied {value}'s request to join",
            Lang::Ja => "{sender}が{value}の参加リクエストを拒否しました",
            Lang::Ko => "{sender} 님이 {value} 님의 참가 요청을 거절했습니다",
            Lang::ZhHans => "{sender} 拒绝了 {value} 的加入请求",
            Lang::ZhHant => "{sender} 拒絕了 {value} 的加入要求",
        },
        K::MemberKicked => match lang(locale) {
            Lang::En => "{sender} removed {value} from the room",
            Lang::Ja => "{sender}が{value}をルームからキックしました",
            Lang::Ko => "{sender} 님이 {value} 님을 방에서 내보냈습니다",
            Lang::ZhHans => "{sender} 将 {value} 移出了房间",
            Lang::ZhHant => "{sender} 將 {value} 移出了聊天室",
        },
        K::MemberKickedAndBanned => match lang(locale) {
            Lang::En => "{sender} kicked and banned {value} from the room",
            Lang::Ja => "{sender}が{value}をキックしてBANしました",
            Lang::Ko => "{sender} 님이 {value} 님을 내보내고 차단했습니다",
            Lang::ZhHans => "{sender} 将 {value} 移出房间并封禁",
            Lang::ZhHant => "{sender} 將 {value} 移出聊天室並封鎖",
        },
        K::MemberBanned => match lang(locale) {
            Lang::En => "{sender} banned {value} from the room",
            Lang::Ja => "{sender}が{value}をBANしました",
            Lang::Ko => "{sender} 님이 {value} 님을 차단했습니다",
            Lang::ZhHans => "{sender} 封禁了 {value}",
            Lang::ZhHant => "{sender} 封鎖了 {value}",
        },
        K::MemberUnbanned => match lang(locale) {
            Lang::En => "{sender} unbanned {value}",
            Lang::Ja => "{sender}が{value}のBANを解除しました",
            Lang::Ko => "{sender} 님이 {value} 님의 차단을 해제했습니다",
            Lang::ZhHans => "{sender} 解除了对 {value} 的封禁",
            Lang::ZhHant => "{sender} 解除了對 {value} 的封鎖",
        },
        K::MalformedEvent => match lang(locale) {
            Lang::En => "This event could not be read.",
            Lang::Ja => "このイベントを読み取れませんでした。",
            Lang::Ko => "이 이벤트를 읽을 수 없습니다.",
            Lang::ZhHans => "无法读取此事件。",
            Lang::ZhHant => "無法讀取此事件。",
        },
        K::UnsupportedMessage => match lang(locale) {
            Lang::En => "This message cannot be displayed yet.",
            Lang::Ja => "このメッセージはまだ表示できません。",
            Lang::Ko => "이 메시지는 아직 표시할 수 없습니다.",
            Lang::ZhHans => "暂时无法显示此消息。",
            Lang::ZhHant => "目前尚無法顯示此訊息。",
        },
        K::UnableToDecrypt => match lang(locale) {
            Lang::En => "Unable to decrypt message",
            Lang::Ja => "メッセージを復号できません",
            Lang::Ko => "메시지를 복호화할 수 없습니다",
            Lang::ZhHans => "无法解密消息",
            Lang::ZhHant => "無法解密訊息",
        },
        K::Poll => match lang(locale) {
            Lang::En => "Poll (viewing and voting are not available yet)",
            Lang::Ja => "投票（表示・回答にはまだ対応していません）",
            Lang::Ko => "투표(보기 및 투표 기능은 아직 지원되지 않음)",
            Lang::ZhHans => "投票（暂不支持查看和投票）",
            Lang::ZhHant => "投票（尚無法檢視及投票）",
        },
        K::LiveLocation => match lang(locale) {
            Lang::En => "Live location (not available yet)",
            Lang::Ja => "リアルタイムの位置情報（まだ対応していません）",
            Lang::Ko => "실시간 위치(아직 지원되지 않음)",
            Lang::ZhHans => "实时位置（暂不支持）",
            Lang::ZhHant => "即時位置（尚無法使用）",
        },
        K::Call => match lang(locale) {
            Lang::En => "Call (not available in Koushi)",
            Lang::Ja => "通話（Koushi では対応していません）",
            Lang::Ko => "통화(Koushi에서 지원되지 않음)",
            Lang::ZhHans => "通话（Koushi 不支持）",
            Lang::ZhHant => "通話（Koushi 不支援）",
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
mod tests {
    use super::*;

    const LOCALES: [CatalogLocale; 5] = [
        CatalogLocale::En,
        CatalogLocale::Ja,
        CatalogLocale::Ko,
        CatalogLocale::ZhHans,
        CatalogLocale::ZhHant,
    ];

    const VALUES: TimelineNoticeValues<'static> = TimelineNoticeValues {
        sender: "Alice",
        value: "Bob",
        old_name: "Room A",
        new_name: "Room B",
    };

    /// Lines that name a second person or user-authored value in `{value}`.
    const USES_VALUE: &[TimelineNoticeI18nKey] = &[
        TimelineNoticeI18nKey::RoomTopicSet,
        TimelineNoticeI18nKey::RoomTopicChanged,
        TimelineNoticeI18nKey::RoomThirdPartyInvite,
        TimelineNoticeI18nKey::MemberInvited,
        TimelineNoticeI18nKey::MemberInvitationRevoked,
        TimelineNoticeI18nKey::MemberKnockAccepted,
        TimelineNoticeI18nKey::MemberKnockDenied,
        TimelineNoticeI18nKey::MemberKicked,
        TimelineNoticeI18nKey::MemberKickedAndBanned,
        TimelineNoticeI18nKey::MemberBanned,
        TimelineNoticeI18nKey::MemberUnbanned,
    ];

    fn uses_value(key: TimelineNoticeI18nKey) -> bool {
        USES_VALUE.contains(&key)
    }

    fn actor_key(key: TimelineNoticeI18nKey) -> bool {
        !matches!(
            key,
            TimelineNoticeI18nKey::MalformedEvent
                | TimelineNoticeI18nKey::UnsupportedMessage
                | TimelineNoticeI18nKey::UnableToDecrypt
                | TimelineNoticeI18nKey::Poll
                | TimelineNoticeI18nKey::LiveLocation
                | TimelineNoticeI18nKey::Call
        )
    }

    #[test]
    fn every_notice_key_has_a_stable_id_and_every_language_text() {
        for &key in TimelineNoticeI18nKey::ALL {
            let id = key.catalog_id();
            assert_eq!(TimelineNoticeI18nKey::from_catalog_id(id), Some(key));
            assert_eq!(
                serde_json::to_value(key).unwrap(),
                serde_json::json!(id),
                "{id}"
            );
            assert!(timeline_notice_template_by_id(CatalogLocale::En, id).is_some());

            let en = timeline_notice_template(CatalogLocale::En, key);
            assert!(!en.trim().is_empty(), "{id}: English");
            for locale in LOCALES {
                let template = timeline_notice_template(locale, key);
                assert!(!template.trim().is_empty(), "{id}: {locale:?}");
                if locale != CatalogLocale::En {
                    assert_ne!(template, en, "{id}: untranslated {locale:?}");
                }
            }
        }
        assert_eq!(
            timeline_notice_template_by_id(CatalogLocale::En, "timeline.notice.unknown"),
            None
        );
    }

    #[test]
    fn every_actor_line_reads_as_a_sentence_in_every_language() {
        for &key in TimelineNoticeI18nKey::ALL {
            if !actor_key(key) {
                continue;
            }
            let id = key.catalog_id();
            for locale in LOCALES {
                let rendered = timeline_notice_text(locale, key, VALUES);
                assert!(
                    rendered.starts_with("Alice"),
                    "{id} {locale:?}: the actor is the subject: {rendered:?}"
                );
                assert!(
                    !rendered.contains("Alice Bob"),
                    "{id} {locale:?}: names sit side by side without roles: {rendered:?}"
                );
                assert!(
                    !rendered.contains("was invited")
                        && !rendered.contains("was kicked")
                        && !rendered.contains("was banned")
                        && !rendered.contains("was unbanned")
                        && !rendered.contains("had their"),
                    "{id} {locale:?}: passive two-name form: {rendered:?}"
                );

                if uses_value(key) {
                    let actor = rendered.find("Alice").unwrap();
                    let target = rendered
                        .find("Bob")
                        .unwrap_or_else(|| panic!("{id} {locale:?}: missing target: {rendered:?}"));
                    assert!(
                        target > actor,
                        "{id} {locale:?}: target after actor: {rendered:?}"
                    );
                } else if key != TimelineNoticeI18nKey::RoomNameSet
                    && key != TimelineNoticeI18nKey::RoomNameChanged
                {
                    assert!(
                        !rendered.contains("Bob"),
                        "{id} {locale:?}: unexpected target: {rendered:?}"
                    );
                }

                match key {
                    TimelineNoticeI18nKey::RoomNameSet => {
                        assert!(rendered.contains("Room B"), "{id} {locale:?}: {rendered:?}");
                        assert!(
                            !rendered.contains("Room A"),
                            "{id} {locale:?}: {rendered:?}"
                        );
                    }
                    TimelineNoticeI18nKey::RoomNameChanged => {
                        assert!(rendered.contains("Room A"), "{id} {locale:?}: {rendered:?}");
                        assert!(rendered.contains("Room B"), "{id} {locale:?}: {rendered:?}");
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn membership_lines_name_actor_and_member_in_every_language() {
        let membership = [
            (TimelineNoticeI18nKey::MemberJoined, false),
            (TimelineNoticeI18nKey::MemberLeft, false),
            (TimelineNoticeI18nKey::MemberInvitationRejected, false),
            (TimelineNoticeI18nKey::MemberKnocked, false),
            (TimelineNoticeI18nKey::MemberKnockRetracted, false),
            (TimelineNoticeI18nKey::MemberUpdated, false),
            (TimelineNoticeI18nKey::MemberChanged, false),
            (TimelineNoticeI18nKey::MemberInvited, true),
            (TimelineNoticeI18nKey::MemberInvitationRevoked, true),
            (TimelineNoticeI18nKey::MemberKnockAccepted, true),
            (TimelineNoticeI18nKey::MemberKnockDenied, true),
            (TimelineNoticeI18nKey::MemberKicked, true),
            (TimelineNoticeI18nKey::MemberKickedAndBanned, true),
            (TimelineNoticeI18nKey::MemberBanned, true),
            (TimelineNoticeI18nKey::MemberUnbanned, true),
        ];
        for (key, names_target) in membership {
            assert!(key.is_membership());
            for locale in LOCALES {
                let rendered = timeline_notice_text(locale, key, VALUES);
                assert!(
                    rendered.starts_with("Alice"),
                    "{key:?} {locale:?}: {rendered:?}"
                );
                assert_eq!(
                    rendered.contains("Bob"),
                    names_target,
                    "{key:?} {locale:?}: {rendered:?}"
                );
            }
        }
    }

    #[test]
    fn japanese_and_korean_actor_particles_follow_profile_lines() {
        assert_eq!(
            timeline_notice_text(CatalogLocale::Ja, TimelineNoticeI18nKey::RoomCreate, VALUES),
            "Aliceがルームを作成しました"
        );
        assert_eq!(
            timeline_notice_text(
                CatalogLocale::Ja,
                TimelineNoticeI18nKey::RoomUpgraded,
                VALUES
            ),
            "Aliceがこのルームを新しいルームに置き換えました"
        );
        assert_eq!(
            timeline_notice_text(
                CatalogLocale::Ja,
                TimelineNoticeI18nKey::RoomNameChangedGeneric,
                VALUES
            ),
            "Aliceがルーム名を変更しました"
        );
        assert_eq!(
            timeline_notice_text(
                CatalogLocale::Ja,
                TimelineNoticeI18nKey::MemberInvited,
                VALUES
            ),
            "AliceがBobを招待しました"
        );
        assert_eq!(
            timeline_notice_text(CatalogLocale::Ko, TimelineNoticeI18nKey::RoomCreate, VALUES),
            "Alice 님이 방을 만들었습니다"
        );
        assert_eq!(
            timeline_notice_text(
                CatalogLocale::Ko,
                TimelineNoticeI18nKey::MemberInvited,
                VALUES
            ),
            "Alice 님이 Bob 님을 초대했습니다"
        );
    }

    #[test]
    fn membership_english_matches_the_issue_table() {
        let expected = [
            (TimelineNoticeI18nKey::MemberJoined, "Alice joined the room"),
            (TimelineNoticeI18nKey::MemberLeft, "Alice left the room"),
            (
                TimelineNoticeI18nKey::MemberInvitationRejected,
                "Alice rejected the invite",
            ),
            (TimelineNoticeI18nKey::MemberKnocked, "Alice knocked"),
            (
                TimelineNoticeI18nKey::MemberKnockRetracted,
                "Alice retracted their knock",
            ),
            (
                TimelineNoticeI18nKey::MemberUpdated,
                "Alice had a membership update",
            ),
            (
                TimelineNoticeI18nKey::MemberChanged,
                "Alice had a membership change",
            ),
            (TimelineNoticeI18nKey::MemberInvited, "Alice invited Bob"),
            (
                TimelineNoticeI18nKey::MemberInvitationRevoked,
                "Alice revoked Bob's invite",
            ),
            (
                TimelineNoticeI18nKey::MemberKnockAccepted,
                "Alice accepted Bob's request to join",
            ),
            (
                TimelineNoticeI18nKey::MemberKnockDenied,
                "Alice denied Bob's request to join",
            ),
            (
                TimelineNoticeI18nKey::MemberKicked,
                "Alice removed Bob from the room",
            ),
            (
                TimelineNoticeI18nKey::MemberKickedAndBanned,
                "Alice kicked and banned Bob from the room",
            ),
            (
                TimelineNoticeI18nKey::MemberBanned,
                "Alice banned Bob from the room",
            ),
            (TimelineNoticeI18nKey::MemberUnbanned, "Alice unbanned Bob"),
        ];
        for (key, sentence) in expected {
            assert_eq!(
                timeline_notice_text(CatalogLocale::En, key, VALUES),
                sentence,
                "{key:?}"
            );
        }
    }
}
