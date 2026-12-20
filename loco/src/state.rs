//! Private per-account cursors and recent logs, including message bodies and attachments.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, ErrorKind, Write};
use std::path::{Path, PathBuf};

use crate::session::{BotList, MsgIdCounter, ReactionState, RoomInfo, SyncState};
use crate::winqt::ChatLog;

// Load owned values, but borrow the maps and logs when writing a snapshot.
#[derive(serde::Deserialize, serde::Serialize)]
struct SavedState<
    Ids = BTreeMap<i64, i64>,
    Logs = Vec<ChatLog>,
    Tokens = BTreeMap<i64, i32>,
    Rx = ReactionState,
    Bots = BTreeMap<i64, BotList>,
    Rooms = BTreeMap<i64, RoomInfo>,
> {
    user_id: i64,
    last_log_id: Ids,
    meta_revision: Ids,
    #[serde(default)]
    room_tokens: Tokens,
    #[serde(default)]
    rooms: Rooms,
    #[serde(default)]
    read_watermarks: Ids,
    #[serde(default)]
    bots: Bots,
    next_msg_id: Option<i32>,
    #[serde(default)]
    recent_logs: Logs,
    #[serde(default = "Vec::new", skip_serializing_if = "Vec::is_empty")]
    reactions: Vec<(i64, i64, Rx)>,
}

fn suffix(path: &Path, tail: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(tail);
    name.into()
}

pub fn path_for(session: &Path) -> PathBuf {
    suffix(session, ".sync.json")
}

pub fn load(path: &Path, user: i64) -> io::Result<SyncState> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(SyncState::default()),
        Err(e) => return Err(e),
    };
    let invalid = || io::Error::new(ErrorKind::InvalidData, "invalid sync state");
    let data: SavedState = serde_json::from_reader(BufReader::new(file)).map_err(|_| invalid())?;
    if data.user_id != user {
        return Err(io::Error::new(ErrorKind::InvalidData, "sync account mismatch"));
    }
    let mut state = SyncState {
        msg_id_counter: data.next_msg_id.map(MsgIdCounter::new).transpose().map_err(|_| invalid())?,
        last_log_id: data.last_log_id,
        meta_revision: data.meta_revision,
        room_tokens: data.room_tokens,
        rooms: data.rooms,
        bots: data.bots,
        read_watermarks: data.read_watermarks,
        ..Default::default()
    };
    for log in data.recent_logs {
        if log.chat_id <= 0 || log.log_id <= 0 {
            return Err(invalid());
        }
        state.recent_logs.remember(log);
    }
    for (chat, log, update) in data.reactions {
        state.recent_logs.update_reactions(chat, log, update);
    }
    if state.rooms.iter().any(|(&chat, room)| {
        chat <= 0 || room.link_id.is_some_and(|id| id <= 0)
            || room.hidden_logs.iter().any(|&id| id <= 0)
            || room.members.iter().any(|(&id, member)| {
                id <= 0 || member.profile.user_id != id || member.last_join_id < 0
                    || member.last_log_id < member.last_join_id
            })
    }) || state.bots.iter().any(|(&chat, list)| {
        chat <= 0 || list.revision < 0 || list.bots.iter().any(|b| b.pid <= 0 || b.uid <= 0)
    }) || state.room_tokens.keys().any(|&id| id <= 0)
        || state.last_log_id.iter().chain(&state.meta_revision).chain(&state.read_watermarks)
            .any(|(&id, &n)| id <= 0 || n < 0)
    {
        return Err(invalid());
    }
    Ok(state)
}

pub fn save(path: &Path, user: i64, state: &SyncState) -> io::Result<()> {
    let tmp = suffix(path, &format!(".tmp-{}", std::process::id()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&tmp)?;
    let result = (|| {
        let snapshot = SavedState {
            user_id: user,
            last_log_id: &state.last_log_id,
            meta_revision: &state.meta_revision,
            room_tokens: &state.room_tokens,
            rooms: &state.rooms,
            bots: &state.bots,
            read_watermarks: &state.read_watermarks,
            next_msg_id: state.msg_id_counter.map(MsgIdCounter::peek),
            recent_logs: state.recent_logs.iter().collect::<Vec<_>>(),
            reactions: state.recent_logs.iter().filter_map(|log| {
                let rx = state.recent_logs.reactions(log.chat_id, log.log_id)?;
                Some((log.chat_id, log.log_id, rx))
            }).collect(),
        };
        let mut writer = BufWriter::new(&file);
        serde_json::to_writer(&mut writer, &snapshot)?;
        writer.flush()?;
        drop(writer);
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
