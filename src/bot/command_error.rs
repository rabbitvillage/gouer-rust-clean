//! Expected command input failures can be shown without exposing internal errors.
use super::lang;

#[derive(Debug, thiserror::Error)]
pub(crate) enum InputError {
    #[error("binding requires a group")]
    BindingGroup,
    #[error("binding actor lacks current management rights")]
    BindingActor,
    #[error("binding bot lacks administrator rights")]
    BindingBot,
    #[error("invalid points amount")]
    Points,
    #[error("missing moderation target")]
    MissingTarget,
    #[error("invalid moderation target")]
    Target,
    #[error("invalid moderation duration")]
    Duration,
    #[error("too many command arguments")]
    ExtraArguments,
}

impl InputError {
    pub fn text(&self, language: &str) -> &'static str {
        let (traditional, simplified, english) = match self {
            Self::BindingGroup => (
                "請在要啟用的群組內傳送 /bind。群主、業主和業主授權的人可以綁定，機器人要是管理員。",
                "请在要启用的群组内发送 /bind。群主、业主和业主授权的人可以绑定，机器人要是管理员。",
                "Send /bind in the group you want to enable. The group's owner, the bot's owners and the people they authorized can bind it, and the bot must be an administrator.",
            ),
            Self::BindingActor => (
                "綁定未完成：只有群主、業主和業主授權的人可以綁定。業主授權的人在別人建的群，要先被那個群設為管理員。",
                "绑定未完成：只有群主、业主和业主授权的人可以绑定。业主授权的人在别人建的群，要先被那个群设为管理员。",
                "Binding was not completed. Only the group's owner, the bot's owners and the people they authorized can bind it; in someone else's group, an authorized person must be made an administrator of it first.",
            ),
            Self::BindingBot => (
                "綁定未完成：請先將機器人設為此群組的管理員，再傳送 /bind。",
                "绑定未完成：请先将机器人设为此群组的管理员，再发送 /bind。",
                "Binding was not completed. Make the bot an administrator in this group, then send /bind again.",
            ),
            Self::Points => (
                "積分增減請輸入整數，單次不超過十億點。回覆目標成員的訊息後，可用 /points 5 加五點、/points -5 減五點；只查詢請用 /points。未回覆訊息時，對象是自己。",
                "积分增减请输入整数，单次不超过十亿点。回复目标成员的消息后，可用 /points 5 加五点、/points -5 减五点；只查询请用 /points。未回复消息时，对象是自己。",
                "Enter a whole number, at most one billion points per adjustment. Reply to the member's message, then use /points 5 to add or /points -5 to subtract. Use /points to query. Without a reply, the target is yourself.",
            ),
            Self::MissingTarget => (
                "缺少操作對象。請回覆目標成員的訊息後重送指令，或在指令後輸入數字使用者編號。例如：回覆訊息後傳送 /mute 5m，可禁言五分鐘。",
                "缺少操作对象。请回复目标成员的消息后重发指令，或在指令后输入数字用户编号。例如：回复消息后发送 /mute 5m，可禁言五分钟。",
                "No target was specified. Reply to the member's message and resend the command, or put their numeric user ID after the command. For example, reply with /mute 5m to mute for five minutes.",
            ),
            Self::Target => (
                "使用者編號須為正整數。請輸入數字編號，或直接回覆目標成員的訊息後重送指令。",
                "用户编号须为正整数。请输入数字编号，或直接回复目标成员的消息后重发指令。",
                "The user ID must be a positive whole number. Enter a numeric ID, or reply to the member's message and resend the command.",
            ),
            Self::Duration => (
                "時間須介於一分鐘與三百六十五日之間。請用分鐘數，或數字加 m（分鐘）、h（小時）、d（日）、w（週），例如 5m 或 2h。",
                "时间须介于一分钟与三百六十五日之间。请用分钟数，或数字加 m（分钟）、h（小时）、d（日）、w（周），例如 5m 或 2h。",
                "Duration must be between one minute and 365 days. Use minutes or a number with m (minutes), h (hours), d (days), or w (weeks), such as 5m or 2h.",
            ),
            Self::ExtraArguments => (
                "指令參數過多，尚未執行。積分指令只接受一個增減數值；群管指令只接受目標編號及適用的時間。回覆目標訊息時，不需要再填編號。",
                "指令参数过多，尚未执行。积分指令只接受一个增减数值；群管指令只接受目标编号及适用的时间。回复目标消息时，不需要再填编号。",
                "Too many arguments; no action was taken. Points commands accept one amount. Moderation commands accept a target ID and, where applicable, a duration. Omit the ID when replying to the target's message.",
            ),
        };
        lang::choose(language, traditional, simplified, english)
    }
}
