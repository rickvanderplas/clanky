//! The conversation between you and Clanky.
//!
//! [`ChatService`] keeps the history and asks a [`Brain`] for replies. The brain is the
//! single seam where an AI backend plugs in: implement [`Brain`] and install it with
//! [`ChatService::set_brain`]. Until then [`EchoBrain`] answers.
//!
//! Each request says who is speaking, in which conversation and over which channel
//! ([`Inbound`]), so a brain can apply per-person behaviour, memory and rights. Replies can
//! be streamed: push text to the [`ReplyStream`] as it arrives and the bubble fills in live.
//!
//! The UI never decides anything here: it shows [`ChatView`] snapshots, which are published
//! as [`ChatChanged`] after every change, and forwards what you type to [`ChatService::send`].
//!
//! Every conversation you take part in is kept in a [`ChatArchive`] (the chat history),
//! installed with [`ChatService::set_archive`]. [`ChatService::new_chat`] starts over with an
//! empty bubble; the previous conversation stays in the history and can be picked up again
//! with [`ChatService::resume`].

use crate::status::{Status, StatusService};
use crate::{Context, EventBus, Module, ModuleError};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Author {
    Clanky,
    You,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatMessage {
    pub id: u64,
    pub author: Author,
    pub text: String,
}

/// One incoming message and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inbound {
    /// Stable id of the conversation this message belongs to.
    pub conversation_id: String,
    /// Where the message came from, e.g. "desktop".
    pub channel: String,
    /// Who is speaking. `None` is the local owner of this device.
    pub speaker: Option<String>,
    pub text: String,
}

/// Everything a [`Brain`] gets for one reply.
#[derive(Debug, Clone, Copy)]
pub struct BrainRequest<'a> {
    pub inbound: &'a Inbound,
    /// The conversation so far, ending with `inbound` as a message from [`Author::You`].
    pub history: &'a [ChatMessage],
}

/// Receives a reply while it is being produced.
pub trait ReplyStream {
    /// Appends `text` to the reply shown so far.
    fn delta(&mut self, text: &str);
}

/// What a [`Brain`] answers: the full text plus optional suggested replies.
/// The text replaces whatever was streamed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Reply {
    pub text: String,
    pub suggestions: Vec<String>,
}

impl Reply {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            suggestions: Vec::new(),
        }
    }

    pub fn with_suggestions(
        mut self,
        suggestions: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        self.suggestions = suggestions.into_iter().map(Into::into).collect();
        self
    }
}

/// Produces Clanky's replies. Called on its own background thread, so it may block for as
/// long as it needs (network, tool steps, model inference). An async implementation can
/// drive its future to completion here, e.g. with its runtime's `block_on`.
pub trait Brain: Send + Sync {
    fn reply(
        &self,
        request: BrainRequest<'_>,
        stream: &mut dyn ReplyStream,
    ) -> Result<Reply, String>;
}

/// Placeholder brain until the AI backend exists: repeats what you said.
pub struct EchoBrain;

impl Brain for EchoBrain {
    fn reply(&self, request: BrainRequest<'_>, _: &mut dyn ReplyStream) -> Result<Reply, String> {
        Ok(Reply::text(format!(
            "You said \"{}\". My brain isn't connected yet, so for now I can only repeat it.",
            request.inbound.text
        )))
    }
}

/// Everything the UI needs to draw the chat bubble.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatView {
    pub messages: Vec<ChatMessage>,
    /// Suggested replies for the last message from Clanky.
    pub suggestions: Vec<String>,
    /// Clanky is working on a reply and hasn't written anything yet.
    pub thinking: bool,
    /// Clanky is working on a reply (thinking or streaming). You can't send until he's done.
    pub answering: bool,
    /// Clanky started this conversation and you haven't opened it yet.
    pub wants_to_talk: bool,
}

/// Published after every change to the conversation.
#[derive(Debug, Clone)]
pub struct ChatChanged(pub ChatView);

/// One message as it is kept in the chat history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedMessage {
    pub author: Author,
    pub text: String,
}

/// A conversation in the chat history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedChat {
    /// Unique across devices and below 2^53, so it survives the trip through the UI.
    pub id: u64,
    /// The first thing you said, shortened.
    pub title: String,
    /// Unix seconds.
    pub started: u64,
    /// Unix seconds of the newest message.
    pub updated: u64,
    /// Position of the first of `messages` in the conversation. Messages never change once
    /// written, so a store only has to add the ones it doesn't have yet. 0 when `messages`
    /// is the whole conversation; more when the oldest ones are no longer in memory.
    #[serde(default)]
    pub offset: usize,
    pub messages: Vec<SavedMessage>,
}

/// A line in the chat history list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChatSummary {
    pub id: u64,
    pub title: String,
    pub started: u64,
    pub updated: u64,
    /// The newest message, shortened.
    pub preview: String,
    pub count: usize,
    /// This is the conversation in the bubble right now.
    pub current: bool,
}

/// Where conversations are kept. The agent's database implements it, which also syncs them
/// across devices.
pub trait ChatArchive: Send + Sync {
    /// Creates or updates a conversation: replaces title and times, and adds the messages
    /// from position `chat.offset` on that it doesn't have yet.
    fn save_chat(&self, chat: &SavedChat);
    /// Every conversation, in any order, with all its messages.
    fn chats(&self) -> Vec<SavedChat>;
    /// One whole conversation (`offset` 0).
    fn chat(&self, id: u64) -> Option<SavedChat>;
    fn delete_chat(&self, id: u64);
}

/// Keeps conversations in memory; the default until a database is installed.
#[derive(Default)]
pub struct MemoryArchive(Mutex<Vec<SavedChat>>);

impl ChatArchive for MemoryArchive {
    fn save_chat(&self, chat: &SavedChat) {
        let mut chats = self.0.lock().unwrap();
        let mut whole = chat.clone();
        whole.offset = 0;
        whole.messages.clear();
        if let Some(i) = chats.iter().position(|c| c.id == chat.id) {
            whole.messages = chats.remove(i).messages;
        }
        whole.messages.truncate(chat.offset);
        whole.messages.extend(chat.messages.iter().cloned());
        chats.push(whole);
    }
    fn chats(&self) -> Vec<SavedChat> {
        self.0.lock().unwrap().clone()
    }
    fn chat(&self, id: u64) -> Option<SavedChat> {
        self.0.lock().unwrap().iter().find(|c| c.id == id).cloned()
    }
    fn delete_chat(&self, id: u64) {
        self.0.lock().unwrap().retain(|c| c.id != id);
    }
}

/// Published when the chat history changed on this device: a conversation was saved,
/// picked up again or deleted.
#[derive(Debug, Clone)]
pub struct ChatHistoryChanged;

/// Published when Clanky starts talking on his own, so the UI can nudge and open the bubble.
#[derive(Debug, Clone)]
pub struct ChatNudge;

/// Messages kept in memory; older ones are dropped.
const MAX_HISTORY: usize = 200;
/// Channel of the desktop chat bubble; its conversation ids start with it.
pub const DESKTOP: &str = "desktop";
/// Longest title in the chat history, in characters.
const TITLE_CHARS: usize = 80;
const PREVIEW_CHARS: usize = 120;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// A new conversation id: microseconds since 1970, never twice the same on this device.
/// Below 2^53 until the 23rd century, and two devices hardly ever start a chat in the
/// same microsecond.
fn new_chat_id() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64;
    let mut last = LAST.load(Ordering::Relaxed);
    loop {
        let next = now.max(last + 1);
        match LAST.compare_exchange(last, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(seen) => last = seen,
        }
    }
}

/// The first line of `text`, at most `max` characters.
fn shorten(text: &str, max: usize) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if line.chars().count() <= max {
        return line.to_string();
    }
    let cut: String = line.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// The conversation id the brain sees for a chat in the bubble.
pub fn conversation_id(chat: u64) -> String {
    format!("{DESKTOP}-{chat}")
}

struct State {
    next_id: u64,
    messages: Vec<ChatMessage>,
    suggestions: Vec<String>,
    answering: bool,
    /// Id of the message being streamed, if any.
    streaming: Option<u64>,
    wants_to_talk: bool,
    /// Bumped by `new_chat` and `resume`, so a reply for another conversation is dropped.
    generation: u64,
    /// Id of this conversation in the chat history.
    chat_id: u64,
    /// When you first said something here, unix seconds.
    started: u64,
    /// Messages dropped from the front of `messages` (see [`MAX_HISTORY`]).
    offset: usize,
}

impl Default for State {
    fn default() -> Self {
        Self {
            next_id: 0,
            messages: Vec::new(),
            suggestions: Vec::new(),
            answering: false,
            streaming: None,
            wants_to_talk: false,
            generation: 0,
            chat_id: new_chat_id(),
            started: 0,
            offset: 0,
        }
    }
}

impl State {
    fn push(&mut self, author: Author, text: String) -> u64 {
        self.next_id += 1;
        self.messages.push(ChatMessage {
            id: self.next_id,
            author,
            text,
        });
        if self.messages.len() > MAX_HISTORY {
            let excess = self.messages.len() - MAX_HISTORY;
            self.messages.drain(..excess);
            self.offset += excess;
        }
        self.next_id
    }

    fn message_mut(&mut self, id: u64) -> Option<&mut ChatMessage> {
        self.messages.iter_mut().rev().find(|m| m.id == id)
    }

    /// Sets the text of the reply in progress, creating its message if needed.
    fn set_reply(&mut self, text: String) {
        match self.streaming.and_then(|id| self.message_mut(id)) {
            Some(m) => m.text = text,
            None => self.streaming = Some(self.push(Author::Clanky, text)),
        }
    }

    /// This conversation for the chat history, once you said something in it.
    fn saved(&self) -> Option<SavedChat> {
        let first = self.messages.iter().find(|m| m.author == Author::You)?;
        Some(SavedChat {
            id: self.chat_id,
            title: shorten(&first.text, TITLE_CHARS),
            started: self.started,
            updated: now_secs(),
            offset: self.offset,
            // A reply still being written is saved once it is complete.
            messages: self
                .messages
                .iter()
                .filter(|m| Some(m.id) != self.streaming)
                .map(|m| SavedMessage {
                    author: m.author,
                    text: m.text.clone(),
                })
                .collect(),
        })
    }

    fn view(&self) -> ChatView {
        ChatView {
            messages: self.messages.clone(),
            suggestions: self.suggestions.clone(),
            thinking: self.answering && self.streaming.is_none(),
            answering: self.answering,
            wants_to_talk: self.wants_to_talk,
        }
    }
}

/// Streams into the conversation, ignoring output once the conversation was cleared.
struct Stream {
    state: Arc<Mutex<State>>,
    events: EventBus,
    generation: u64,
    text: String,
}

impl ReplyStream for Stream {
    fn delta(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.text.push_str(text);
        let view = {
            let mut st = self.state.lock().unwrap();
            if st.generation != self.generation {
                return;
            }
            st.set_reply(self.text.clone());
            st.view()
        };
        self.events.publish(ChatChanged(view));
    }
}

type SharedArchive = Arc<RwLock<Arc<dyn ChatArchive>>>;

/// Saves a conversation in the history, if there is one to save.
fn archive(archive: &SharedArchive, events: &EventBus, chat: Option<SavedChat>) {
    if let Some(chat) = chat {
        archive.read().unwrap().save_chat(&chat);
        events.publish(ChatHistoryChanged);
    }
}

/// Service provided by [`ChatModule`].
pub struct ChatService {
    events: EventBus,
    status: Arc<StatusService>,
    brain: RwLock<Arc<dyn Brain>>,
    state: Arc<Mutex<State>>,
    archive: SharedArchive,
}

impl ChatService {
    pub fn new(events: EventBus, status: Arc<StatusService>, brain: Arc<dyn Brain>) -> Self {
        Self {
            events,
            status,
            brain: RwLock::new(brain),
            state: Arc::default(),
            archive: Arc::new(RwLock::new(Arc::new(MemoryArchive::default()))),
        }
    }

    /// Keeps the chat history in `store`, e.g. the agent's database.
    pub fn set_archive(&self, store: Arc<dyn ChatArchive>) {
        *self.archive.write().unwrap() = store;
        self.events.publish(ChatHistoryChanged);
    }

    /// The chat history, newest first. A non-empty `query` keeps the conversations that
    /// mention it, ignoring case.
    pub fn history(&self, query: &str) -> Vec<ChatSummary> {
        let current = self.state.lock().unwrap().chat_id;
        let query = query.trim().to_lowercase();
        let mut list: Vec<ChatSummary> = self
            .archive
            .read()
            .unwrap()
            .chats()
            .into_iter()
            .filter(|c| {
                query.is_empty()
                    || c.title.to_lowercase().contains(&query)
                    || c.messages
                        .iter()
                        .any(|m| m.text.to_lowercase().contains(&query))
            })
            .map(|c| ChatSummary {
                id: c.id,
                preview: c
                    .messages
                    .last()
                    .map(|m| shorten(&m.text, PREVIEW_CHARS))
                    .unwrap_or_default(),
                count: c.messages.len(),
                current: c.id == current,
                title: c.title,
                started: c.started,
                updated: c.updated,
            })
            .collect();
        list.sort_by(|a, b| b.updated.cmp(&a.updated).then(b.id.cmp(&a.id)));
        list
    }

    /// One conversation from the history.
    pub fn saved_chat(&self, id: u64) -> Option<SavedChat> {
        self.archive.read().unwrap().chat(id)
    }

    /// Removes a conversation from the history. Deleting the one in the bubble also
    /// empties the bubble.
    pub fn delete_chat(&self, id: u64) {
        self.archive.read().unwrap().delete_chat(id);
        if self.state.lock().unwrap().chat_id == id {
            self.reset(State::default());
        }
        self.events.publish(ChatHistoryChanged);
    }

    /// Starts over: an empty bubble and a new conversation, so Clanky forgets what was
    /// said. The previous conversation stays in the history. A reply still on its way is
    /// dropped.
    pub fn new_chat(&self) {
        let saved = self.state.lock().unwrap().saved();
        archive(&self.archive, &self.events, saved);
        self.reset(State::default());
    }

    /// Brings a conversation from the history back into the bubble, to continue it.
    /// Returns false when there is no such conversation.
    pub fn resume(&self, id: u64) -> bool {
        let Some(chat) = self.saved_chat(id) else {
            return false;
        };
        let saved = {
            let st = self.state.lock().unwrap();
            (st.chat_id != id).then(|| st.saved()).flatten()
        };
        archive(&self.archive, &self.events, saved);
        let mut next = State {
            chat_id: chat.id,
            started: chat.started,
            ..State::default()
        };
        for m in chat.messages {
            next.push(m.author, m.text);
        }
        self.reset(next);
        self.events.publish(ChatHistoryChanged);
        true
    }

    /// Replaces the conversation in the bubble, keeping message ids unique so the UI
    /// animates the new messages.
    fn reset(&self, mut next: State) {
        {
            let mut st = self.state.lock().unwrap();
            let base = st.next_id;
            for m in &mut next.messages {
                m.id += base;
            }
            next.next_id += base;
            next.generation = st.generation + 1;
            *st = next;
        }
        if matches!(self.status.current(), Status::Thinking | Status::NeedsYou) {
            self.status.set(Status::Idle);
        }
        self.publish();
    }

    /// Replaces the brain, e.g. when the AI module starts.
    pub fn set_brain(&self, brain: Arc<dyn Brain>) {
        *self.brain.write().unwrap() = brain;
    }

    pub fn view(&self) -> ChatView {
        self.state.lock().unwrap().view()
    }

    /// Clanky starts talking on his own. The UI nudges, then opens the bubble.
    pub fn say(&self, reply: Reply) {
        let saved = {
            let mut st = self.state.lock().unwrap();
            st.push(Author::Clanky, reply.text);
            st.suggestions = reply.suggestions;
            st.wants_to_talk = true;
            st.saved()
        };
        self.status.set(Status::NeedsYou);
        self.publish();
        archive(&self.archive, &self.events, saved);
        self.events.publish(ChatNudge);
    }

    /// You opened the bubble: Clanky stops asking for attention.
    pub fn acknowledge(&self) {
        let changed = std::mem::take(&mut self.state.lock().unwrap().wants_to_talk);
        if changed {
            if self.status.current() == Status::NeedsYou {
                self.status.set(Status::Idle);
            }
            self.publish();
        }
    }

    /// Sends your message from the desktop bubble and asks the brain for a reply on a
    /// background thread. Returns false for empty input or while Clanky is still answering.
    pub fn send(&self, text: &str) -> bool {
        let text = text.trim();
        if text.is_empty() {
            return false;
        }
        let (inbound, history, generation, saved) = {
            let mut st = self.state.lock().unwrap();
            if st.answering {
                return false;
            }
            let inbound = Inbound {
                conversation_id: conversation_id(st.chat_id),
                channel: DESKTOP.into(),
                speaker: None,
                text: text.to_string(),
            };
            if st.started == 0 {
                st.started = now_secs();
            }
            st.push(Author::You, inbound.text.clone());
            st.suggestions.clear();
            st.answering = true;
            st.streaming = None;
            st.wants_to_talk = false;
            (inbound, st.messages.clone(), st.generation, st.saved())
        };
        self.status.set(Status::Thinking);
        self.publish();
        archive(&self.archive, &self.events, saved);

        let brain = self.brain.read().unwrap().clone();
        let state = self.state.clone();
        let events = self.events.clone();
        let status = self.status.clone();
        let store = self.archive.clone();
        std::thread::spawn(move || {
            let mut stream = Stream {
                state: state.clone(),
                events: events.clone(),
                generation,
                text: String::new(),
            };
            let request = BrainRequest {
                inbound: &inbound,
                history: &history,
            };
            let reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                brain.reply(request, &mut stream)
            }))
            .unwrap_or_else(|_| Err("the brain crashed".to_string()));
            let (view, saved) = {
                let mut st = state.lock().unwrap();
                if st.generation != generation {
                    return;
                }
                match &reply {
                    Ok(r) => {
                        st.set_reply(r.text.clone());
                        st.suggestions = r.suggestions.clone();
                    }
                    Err(e) => {
                        st.streaming = None;
                        st.push(
                            Author::Clanky,
                            format!("Something went wrong while I was thinking: {e}"),
                        );
                    }
                }
                st.answering = false;
                st.streaming = None;
                (st.view(), st.saved())
            };
            status.set(if reply.is_ok() {
                Status::Idle
            } else {
                Status::Error
            });
            events.publish(ChatChanged(view));
            archive(&store, &events, saved);
        });
        true
    }

    fn publish(&self) {
        self.events.publish(ChatChanged(self.view()));
    }
}

/// Provides [`ChatService`]. Starts with [`EchoBrain`] unless another brain is given.
pub struct ChatModule {
    brain: Arc<dyn Brain>,
}

impl ChatModule {
    pub fn new(brain: Arc<dyn Brain>) -> Self {
        Self { brain }
    }
}

impl Default for ChatModule {
    fn default() -> Self {
        Self::new(Arc::new(EchoBrain))
    }
}

impl Module for ChatModule {
    fn id(&self) -> &'static str {
        "chat"
    }
    fn name(&self) -> &'static str {
        "Chat"
    }
    fn depends_on(&self) -> &'static [&'static str] {
        &["status"]
    }
    fn setup(&mut self, ctx: &Context) -> Result<(), ModuleError> {
        let status = ctx.require::<StatusService>()?;
        ctx.provide(Arc::new(ChatService::new(
            ctx.events.clone(),
            status,
            self.brain.clone(),
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn service(brain: Arc<dyn Brain>) -> (ChatService, Arc<StatusService>) {
        let bus = EventBus::new();
        let status = Arc::new(StatusService::new(bus.clone(), Duration::from_secs(5)));
        (ChatService::new(bus, status.clone(), brain), status)
    }

    fn wait_until(mut f: impl FnMut() -> bool) {
        let start = Instant::now();
        while !f() {
            assert!(start.elapsed() < Duration::from_secs(2), "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn send_gets_a_reply_and_drives_status() {
        let (chat, status) = service(Arc::new(EchoBrain));
        assert!(!chat.send("   "));
        assert!(chat.send(" hello "));
        assert!(chat.view().answering);
        assert_eq!(status.current(), Status::Thinking);
        assert!(!chat.send("again"), "one reply at a time");

        wait_until(|| !chat.view().answering);
        let v = chat.view();
        assert_eq!(v.messages.len(), 2);
        assert_eq!(v.messages[0].author, Author::You);
        assert_eq!(v.messages[0].text, "hello");
        assert_eq!(v.messages[1].author, Author::Clanky);
        assert!(v.messages[1].text.contains("\"hello\""));
        assert_eq!(status.current(), Status::Idle);
    }

    #[test]
    fn say_nudges_until_acknowledged() {
        let (chat, status) = service(Arc::new(EchoBrain));
        let nudges = Arc::new(Mutex::new(0));
        let n = nudges.clone();
        chat.events
            .subscribe::<ChatNudge>(move |_| *n.lock().unwrap() += 1);

        chat.say(Reply::text("Hi there.").with_suggestions(["Hi", "Later"]));
        assert_eq!(*nudges.lock().unwrap(), 1);
        assert!(chat.view().wants_to_talk);
        assert_eq!(chat.view().suggestions, ["Hi", "Later"]);
        assert_eq!(status.current(), Status::NeedsYou);

        chat.acknowledge();
        assert!(!chat.view().wants_to_talk);
        assert_eq!(status.current(), Status::Idle);
    }

    /// Streams two chunks, checking what the request carries, then finishes.
    struct Streaming;
    impl Brain for Streaming {
        fn reply(&self, req: BrainRequest<'_>, out: &mut dyn ReplyStream) -> Result<Reply, String> {
            assert!(req.inbound.conversation_id.starts_with("desktop-"));
            assert_eq!(req.inbound.speaker, None);
            assert_eq!(req.history.last().unwrap().text, req.inbound.text);
            out.delta("Hel");
            out.delta("lo");
            Ok(Reply::text("Hello!").with_suggestions(["Hi"]))
        }
    }

    #[test]
    fn streamed_reply_fills_one_message() {
        let bus = EventBus::new();
        let views = Arc::new(Mutex::new(Vec::new()));
        let v = views.clone();
        bus.subscribe::<ChatChanged>(move |e| v.lock().unwrap().push(e.0.clone()));
        let status = Arc::new(StatusService::new(bus.clone(), Duration::from_secs(5)));
        let chat = ChatService::new(bus, status, Arc::new(Streaming));

        chat.send("hey");
        wait_until(|| !chat.view().answering);
        let views = views.lock().unwrap();
        let texts: Vec<_> = views
            .iter()
            .filter_map(|v| v.messages.get(1).map(|m| (m.text.clone(), v.thinking)))
            .collect();
        assert_eq!(
            texts,
            [
                ("Hel".to_string(), false),
                ("Hello".to_string(), false),
                ("Hello!".to_string(), false)
            ]
        );
        assert!(views[0].thinking, "thinking until the first chunk");
        let last = chat.view();
        assert_eq!(last.messages.len(), 2);
        assert_eq!(last.suggestions, ["Hi"]);
    }

    struct Failing;
    impl Brain for Failing {
        fn reply(&self, _: BrainRequest<'_>, _: &mut dyn ReplyStream) -> Result<Reply, String> {
            Err("no signal".into())
        }
    }

    struct Panicking;
    impl Brain for Panicking {
        fn reply(&self, _: BrainRequest<'_>, _: &mut dyn ReplyStream) -> Result<Reply, String> {
            panic!("boom")
        }
    }

    #[test]
    fn brain_errors_and_panics_become_messages() {
        for brain in [Arc::new(Failing) as Arc<dyn Brain>, Arc::new(Panicking)] {
            let (chat, status) = service(brain);
            chat.send("hi");
            wait_until(|| !chat.view().answering);
            assert!(chat.view().messages[1]
                .text
                .starts_with("Something went wrong"));
            assert_eq!(status.current(), Status::Error);
        }
    }

    #[test]
    fn set_brain_and_clear() {
        struct Fixed;
        impl Brain for Fixed {
            fn reply(&self, _: BrainRequest<'_>, _: &mut dyn ReplyStream) -> Result<Reply, String> {
                Ok(Reply::text("fixed"))
            }
        }
        let (chat, _) = service(Arc::new(EchoBrain));
        chat.set_brain(Arc::new(Fixed));
        chat.send("x");
        wait_until(|| !chat.view().answering);
        assert_eq!(chat.view().messages[1].text, "fixed");
        chat.new_chat();
        assert!(chat.view().messages.is_empty());
    }

    /// Answers with the conversation id it was given.
    struct Conversation;
    impl Brain for Conversation {
        fn reply(&self, req: BrainRequest<'_>, _: &mut dyn ReplyStream) -> Result<Reply, String> {
            Ok(Reply::text(format!(
                "{} {}",
                req.inbound.conversation_id,
                req.history.len()
            )))
        }
    }

    fn answered(chat: &ChatService, text: &str) {
        assert!(chat.send(text));
        wait_until(|| !chat.view().answering);
    }

    #[test]
    fn new_chat_keeps_the_old_one_in_the_history() {
        let (chat, _) = service(Arc::new(Conversation));
        let changes = Arc::new(Mutex::new(0));
        let c = changes.clone();
        chat.events
            .subscribe::<ChatHistoryChanged>(move |_| *c.lock().unwrap() += 1);

        // A greeting alone is not a conversation yet.
        chat.say(Reply::text("Good morning."));
        assert!(chat.history("").is_empty());

        answered(&chat, "First question\nwith a second line");
        let first = chat.view().messages[2].text.clone();
        let first_conversation = first.split(' ').next().unwrap().to_string();
        let history = chat.history("");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].title, "First question");
        assert_eq!(history[0].count, 3);
        assert!(history[0].current);
        assert!(*changes.lock().unwrap() >= 2);

        chat.new_chat();
        assert!(chat.view().messages.is_empty());
        answered(&chat, "Second");
        let second = &chat.view().messages[1].text;
        assert!(
            !second.starts_with(&first_conversation),
            "a new conversation id"
        );
        assert!(second.ends_with(" 1"), "the brain sees only the new chat");

        let history = chat.history("");
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].title, "Second");
        assert_eq!(
            chat.history("SECOND line").len(),
            1,
            "searches the messages too"
        );
        assert!(chat.history("nothing like it").is_empty());
        assert!(history[0].current && !history[1].current);
        let old = chat.saved_chat(history[1].id).unwrap();
        assert_eq!(old.messages.len(), 3);
        assert_eq!(old.messages[0].author, Author::Clanky);
    }

    #[test]
    fn resume_continues_an_old_chat() {
        let (chat, _) = service(Arc::new(Conversation));
        answered(&chat, "Old");
        let old = chat.history("")[0].id;
        chat.new_chat();
        answered(&chat, "New");

        assert!(chat.resume(old));
        let v = chat.view();
        assert_eq!(v.messages.len(), 2);
        assert_eq!(v.messages[0].text, "Old");
        answered(&chat, "Again");
        let reply = &chat.view().messages[3].text;
        assert_eq!(reply, &format!("{} 3", conversation_id(old)));
        assert_eq!(chat.saved_chat(old).unwrap().messages.len(), 4);
        assert_eq!(chat.history("").len(), 2);
        assert!(!chat.resume(12345));
    }

    #[test]
    fn deleting_the_current_chat_empties_the_bubble() {
        let (chat, _) = service(Arc::new(Conversation));
        answered(&chat, "Gone soon");
        let id = chat.history("")[0].id;
        chat.delete_chat(id);
        assert!(chat.history("").is_empty());
        assert!(chat.view().messages.is_empty());
        answered(&chat, "Fresh");
        assert_ne!(chat.history("")[0].id, id);
    }

    #[test]
    fn a_reply_for_an_abandoned_chat_is_dropped() {
        struct Slow;
        impl Brain for Slow {
            fn reply(&self, _: BrainRequest<'_>, _: &mut dyn ReplyStream) -> Result<Reply, String> {
                std::thread::sleep(Duration::from_millis(50));
                Ok(Reply::text("late"))
            }
        }
        let (chat, _) = service(Arc::new(Slow));
        chat.send("hi");
        chat.new_chat();
        assert!(!chat.view().answering);
        std::thread::sleep(Duration::from_millis(120));
        assert!(chat.view().messages.is_empty());
        // The abandoned chat is in the history with what you said.
        let history = chat.history("");
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].count, 1);
    }

    #[test]
    fn memory_archive_adds_only_new_messages() {
        let msg = |t: &str| SavedMessage {
            author: Author::You,
            text: t.into(),
        };
        let a = MemoryArchive::default();
        let mut chat = SavedChat {
            id: 1,
            title: "a".into(),
            started: 1,
            updated: 1,
            offset: 0,
            messages: vec![msg("a"), msg("b")],
        };
        a.save_chat(&chat);
        chat.offset = 1;
        chat.messages = vec![msg("b"), msg("c")];
        a.save_chat(&chat);
        let texts: Vec<_> = a
            .chat(1)
            .unwrap()
            .messages
            .into_iter()
            .map(|m| m.text)
            .collect();
        assert_eq!(texts, ["a", "b", "c"]);
    }

    #[test]
    fn titles_are_shortened() {
        let long = "word ".repeat(40);
        let t = shorten(&long, TITLE_CHARS);
        assert_eq!(t.chars().count(), TITLE_CHARS);
        assert!(t.ends_with('…'));
        assert_eq!(shorten("\n\n  hi  \nthere", 10), "hi");
        assert!(new_chat_id() < 1 << 53);
        assert_ne!(new_chat_id(), new_chat_id());
    }
}
