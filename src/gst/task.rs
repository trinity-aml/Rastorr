//! One film for one viewer.

use super::Error;
use super::external::{Loader, Track};
use super::film::Film;
use super::mp4::{Segment, Variant};
use super::runner::{Output, Patience, Runner, Signal};
use super::subtitles::{Store, empty_segment};
use bytes::Bytes;
use std::sync::{Arc, Mutex, PoisonError, RwLock, Weak};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use tokio::task::spawn_blocking;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

/// Up to this far ahead, segments between are made and thrown away instead of jumping. A jump
/// takes a second or two, and encoding what nobody sees can be slower than playing it.
const MAX_CATCH_UP_SECONDS: i64 = 12;
/// How long subtitles that are not there yet are waited for
const SUBTITLE_WAIT: Duration = Duration::from_secs(5);

/// What controls the pipeline. A task has only one; other requests have to wait for it.
struct State {
    /// The last segment that was sent, or the one before the first
    last_sent: Option<usize>,
    /// `None` once the task has been removed
    runner: Option<Runner>,
}

pub struct Task {
    pub film: Arc<Film>,
    output: Arc<Output>,
    state: Arc<AsyncMutex<State>>,
    last_active: Mutex<Instant>,
    external: RwLock<Vec<Track>>,
    external_loader: AsyncMutex<Loader>,
    /// Cancelled when the task is removed
    stop: CancellationToken,
}

impl Task {
    /// Loads GStreamer if that has not been done. The pipeline starts with the first request.
    pub async fn create(film: Film) -> Result<Arc<Self>, Error> {
        let (film, output) = (Arc::new(film), Arc::new(Output::default()));
        let (signals, received) = unbounded_channel();
        let runner = {
            let (film, output) = (Arc::clone(&film), Arc::clone(&output));
            blocking(move || Runner::new(film, output, signals)).await?
        };
        let task = Arc::new(Self {
            film,
            output,
            state: Arc::new(AsyncMutex::new(State { last_sent: None, runner: Some(runner) })),
            last_active: Mutex::new(Instant::now()),
            external: RwLock::default(),
            external_loader: AsyncMutex::default(),
            stop: CancellationToken::new(),
        });
        tokio::spawn(watch(Arc::downgrade(&task), received));
        Ok(task)
    }

    pub fn touch(&self) {
        *self.last_active.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    pub fn last_active(&self) -> Instant {
        *self.last_active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether a viewer waits for something.
    pub fn is_busy(&self) -> bool {
        self.state.try_lock().is_err()
    }

    /// Whether there is a pipeline that can be stopped.
    pub fn is_running(&self) -> bool {
        self.state.try_lock().is_ok_and(|state| state.runner.as_ref().is_some_and(|runner| !runner.is_frozen()))
    }

    pub fn is_removed(&self) -> bool {
        self.stop.is_cancelled()
    }

    /// Works with the pipeline in another thread. The work is told to stop if the client leaves or
    /// the task is removed.
    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut State, &Patience) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let mut state: OwnedMutexGuard<State> = Arc::clone(&self.state).lock_owned().await;
        let cancel = self.stop.child_token();
        let _on_leave = cancel.clone().drop_guard();
        blocking(move || work(&mut state, &Patience::new(cancel))).await
    }

    /// Waits until the start of the MP4 file is there.
    pub async fn ensure_init(&self, audio: i64, index: usize) -> Result<(), Error> {
        self.film.check(index)?;
        let output = Arc::clone(&self.output);
        self.run(move |state, patience| {
            if output.has_init() && (index == 0 || state.last_sent.is_some()) {
                return Ok(());
            }
            state.runner.as_mut().ok_or(Error::NotFound)?.ensure_init(audio, index, patience)?;
            if state.last_sent.is_none() {
                state.last_sent = index.checked_sub(1);
            }
            Ok(())
        })
        .await
    }

    pub fn has_init(&self) -> bool {
        self.output.has_init()
    }

    pub fn init(&self) -> Option<Bytes> {
        self.output.init().map(|(data, _)| data)
    }

    pub fn variant(&self) -> Option<Variant> {
        self.output.init().and_then(|(_, variant)| variant)
    }

    pub async fn segment(&self, index: usize, audio: i64) -> Result<Segment, Error> {
        self.film.check(index)?;
        let film = Arc::clone(&self.film);
        self.run(move |state, patience| state.segment(&film, index, audio, patience)).await
    }

    /// Stops the pipeline if nobody has asked for anything since then.
    pub async fn freeze_if_inactive(self: &Arc<Self>, since: Instant) {
        let task = Arc::clone(self);
        let freeze = self.run(move |state, _| {
            if task.last_active() < since
                && let Some(runner) = state.runner.as_mut().filter(|runner| !runner.is_frozen())
            {
                runner.freeze();
            }
            Ok(())
        });
        let _ = freeze.await;
    }

    /// Ends the pipeline. Requests that are waiting for it are given up.
    pub async fn remove(&self) {
        self.stop.cancel();
        let end = self.run(|state, _| {
            state.runner = None;
            Ok(())
        });
        let _ = end.await;
    }

    // ----- subtitles

    pub fn external_subtitles(&self) -> Vec<Track> {
        self.external.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Loads subtitles from files next to the film, unless that has been done.
    pub async fn load_external_subtitles(&self, own_url: &str) {
        if !self.film.config.subtitles {
            return;
        }
        let url = super::service::address(own_url, "subs", self.film.hash(), &self.film.file);
        let mut loader = self.external_loader.lock().await;
        if let Some(tracks) = loader.load(&url, &self.film).await {
            *self.external.write().unwrap_or_else(PoisonError::into_inner) = tracks;
        }
    }

    fn subtitles(&self, track: usize) -> Option<Arc<Store>> {
        let external = self.external.read().unwrap_or_else(PoisonError::into_inner);
        let external = external.iter().find(|other| other.index == track).map(|track| Arc::clone(&track.store));
        external.or_else(|| self.output.subtitles(track))
    }

    /// The subtitles of a segment. They arrive together with its video, so this may have to wait
    /// until somebody asks for that; after some time it returns what is there.
    pub async fn subtitle_segment(&self, track: usize, index: usize) -> String {
        let part = self.film.range_of(index);
        let deadline = Instant::now() + SUBTITLE_WAIT;
        while !self.is_removed()
            && let Some(store) = self.subtitles(track)
        {
            let is_open = store.wait(part.end, deadline.saturating_duration_since(Instant::now())).await;
            if is_open || Instant::now() >= deadline {
                return store.segment(&part);
            }
            // the pipeline has been started again, with other stores
        }
        empty_segment(part.start)
    }
}

impl State {
    fn segment(&mut self, film: &Film, index: usize, audio: i64, patience: &Patience) -> Result<Segment, Error> {
        let runner = self.runner.as_mut().ok_or(Error::NotFound)?;
        let has_to_jump = match self.last_sent {
            _ if runner.is_frozen() => true,
            None => index > 0,
            Some(last) if index == last => !runner.has(index),
            Some(last) => {
                let ahead = index.checked_sub(last).filter(|_| film.cues.is_none());
                let max_ahead = usize::try_from(MAX_CATCH_UP_SECONDS / film.config.segment_seconds).unwrap_or(0);
                match ahead {
                    Some(ahead) if ahead <= max_ahead => {
                        for skipped in last + 1..index {
                            runner.segment(skipped, audio, patience)?;
                            self.last_sent = Some(skipped);
                        }
                        false
                    }
                    _ => index != last + 1,
                }
            }
        };
        if has_to_jump {
            runner.seek(film.start_of(index), patience)?;
            // players give up after some seconds and ask again, which must not be another jump
            self.last_sent = index.checked_sub(1);
        }
        let segment = runner.segment(index, audio, patience)?;
        self.last_sent = Some(index);
        Ok(segment)
    }
}

/// Handles what the pipeline tells between requests.
async fn watch(task: Weak<Task>, mut signals: UnboundedReceiver<Signal>) {
    while let Some(signal) = signals.recv().await {
        let Some(task) = task.upgrade() else { return };
        let handle = task.run(move |state, _| {
            if let Some(runner) = &mut state.runner {
                runner.on_signal(&signal);
            }
            Ok(())
        });
        let _ = handle.await;
    }
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, Error> + Send + 'static) -> Result<T, Error> {
    match spawn_blocking(work).await {
        Ok(result) => result,
        Err(err) if err.is_panic() => std::panic::resume_unwind(err.into_panic()),
        // the server is about to stop
        Err(_) => Err(Error::Closed),
    }
}
