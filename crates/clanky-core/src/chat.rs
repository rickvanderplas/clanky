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

use crate::status::{Status, StatusService};
use crate::{Context, EventBus, Module, ModuleError};
use serde::Serialize;
use std::sync::{Arc, Mutex, RwLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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

/// Published when Clanky starts talking on his own, so the UI can nudge and open the bubble.
#[derive(Debug, Clone)]
pub struct ChatNudge;

/// Messages kept in memory; older ones are dropped.
const MAX_HISTORY: usize = 200;
/// Conversation id and channel of the desktop chat bubble.
pub const DESKTOP: &str = "desktop";

#[derive(Default)]
struct State {
    next_id: u64,
    messages: Vec<ChatMessage>,
    suggestions: Vec<String>,
    answering: bool,
    /// Id of the message being streamed, if any.
    streaming: Option<u64>,
    wants_to_talk: bool,
    /// Bumped by `clear`, so a reply for a cleared conversation is dropped.
    generation: u64,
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

/// Service provided by [`ChatModule`].
pub struct ChatService {
    events: EventBus,
    status: Arc<StatusService>,
    brain: RwLock<Arc<dyn Brain>>,
    state: Arc<Mutex<State>>,
}

impl ChatService {
    pub fn new(events: EventBus, status: Arc<StatusService>, brain: Arc<dyn Brain>) -> Self {
        Self {
            events,
            status,
            brain: RwLock::new(brain),
            state: Arc::default(),
        }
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
        {
            let mut st = self.state.lock().unwrap();
            st.push(Author::Clanky, reply.text);
            st.suggestions = reply.suggestions;
            st.wants_to_talk = true;
        }
        self.status.set(Status::NeedsYou);
        self.publish();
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
        let inbound = Inbound {
            conversation_id: DESKTOP.into(),
            channel: DESKTOP.into(),
            speaker: None,
            text: text.to_string(),
        };
        let (history, generation) = {
            let mut st = self.state.lock().unwrap();
            if st.answering {
                return false;
            }
            st.push(Author::You, inbound.text.clone());
            st.suggestions.clear();
            st.answering = true;
            st.streaming = None;
            st.wants_to_talk = false;
            (st.messages.clone(), st.generation)
        };
        self.status.set(Status::Thinking);
        self.publish();

        let brain = self.brain.read().unwrap().clone();
        let state = self.state.clone();
        let events = self.events.clone();
        let status = self.status.clone();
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
            let view = {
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
                st.view()
            };
            status.set(if reply.is_ok() {
                Status::Idle
            } else {
                Status::Error
            });
            events.publish(ChatChanged(view));
        });
        true
    }

    /// Forgets the conversation.
    pub fn clear(&self) {
        {
            let mut st = self.state.lock().unwrap();
            let generation = st.generation + 1;
            *st = State {
                next_id: st.next_id,
                generation,
                ..State::default()
            };
        }
        if matches!(self.status.current(), Status::Thinking | Status::NeedsYou) {
            self.status.set(Status::Idle);
        }
        self.publish();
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
            assert_eq!(req.inbound.conversation_id, DESKTOP);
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
        chat.clear();
        assert!(chat.view().messages.is_empty());
    }
}
