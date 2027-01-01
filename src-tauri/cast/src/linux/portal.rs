//! Asks the desktop for a screen.

use std::os::fd::OwnedFd;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake};
use std::thread::Thread;
use std::time::{Duration, Instant};

use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, ResponseError, Session};

use crate::signaling::{Error, Result};

/// A screen that the desktop shares until this is dropped.
pub struct Share {
    portal: Screencast,
    session: Session<Screencast>,
    pub node: u32,
    /// Gets the same screen next time without asking, if the desktop can do that. Each one works once.
    pub token: Option<String>,
}

impl Share {
    /// Lets the user pick a screen, or takes the one that the token stands for. Returns nothing once `go_on` says no.
    pub fn ask(token: Option<&str>, go_on: impl Fn() -> bool) -> Result<Option<Share>> {
        let opening = async {
            let portal = Screencast::new().await?;
            let session = portal.create_session(Default::default()).await?;
            Ok::<_, ashpd::Error>((portal, session))
        };
        let opened = wait_while(opening, &go_on).transpose().map_err(|e| {
            Error::Rejected(format!(
                "This desktop doesn't let apps see the screen. Casting only sound still works. ({e})"
            ))
        })?;
        let Some((portal, session)) = opened else { return Ok(None) };
        let asking = async {
            let mut wanted = SelectSourcesOptions::default().set_sources(SourceType::MONITOR);
            if portal.available_cursor_modes().await.is_ok_and(|modes| modes.contains(CursorMode::EMBEDDED)) {
                wanted = wanted.set_cursor_mode(CursorMode::EMBEDDED);
            }
            if portal.version() >= 4 {
                wanted = wanted.set_persist_mode(PersistMode::ExplicitlyRevoked).set_restore_token(token);
            }
            portal.select_sources(&session, wanted).await?.response()?;
            portal.start(&session, None, Default::default()).await?.response()
        };
        let answer = wait_while(asking, &go_on).transpose();
        let first = answer.map(|answer| {
            let answer = answer?;
            Some((answer.streams().first()?.pipe_wire_node_id(), answer.restore_token().map(str::to_owned)))
        });
        match first {
            Ok(Some((node, token))) => Ok(Some(Share { portal, session, node, token })),
            other => {
                close(&session); // Also closes the dialog.
                match other {
                    Ok(_) if !go_on() => Ok(None),
                    Ok(_) | Err(ashpd::Error::Response(ResponseError::Cancelled)) => {
                        Err(Error::Rejected("No screen was picked.".into()))
                    }
                    Err(e) => Err(Error::Rejected(format!("The desktop didn't share a screen: {e}"))),
                }
            }
        }
    }

    /// Connects to where the pictures come from.
    pub fn pipewire(&self) -> Result<OwnedFd> {
        wait(self.portal.open_pipe_wire_remote(&self.session, Default::default()))
            .map_err(|e| Error::Broken(e.to_string()))
    }
}

impl Drop for Share {
    fn drop(&mut self) {
        close(&self.session);
    }
}

/// Some desktops only answer once their dialog is gone, so this doesn't wait for long.
fn close(session: &Session<Screencast>) {
    let since = Instant::now();
    wait_while(session.close(), || since.elapsed() < Duration::from_millis(300));
}

struct Waker(Thread);

impl Wake for Waker {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

fn wait<T>(future: impl Future<Output = T>) -> T {
    wait_while(future, || true).expect("it goes on")
}

/// Waits for the result, or returns nothing once `go_on` says no.
fn wait_while<T>(future: impl Future<Output = T>, go_on: impl Fn() -> bool) -> Option<T> {
    let mut future = pin!(future);
    let waker = Arc::new(Waker(std::thread::current())).into();
    loop {
        if let Poll::Ready(result) = future.as_mut().poll(&mut Context::from_waker(&waker)) {
            return Some(result);
        }
        if !go_on() {
            return None;
        }
        std::thread::park_timeout(Duration::from_millis(100));
    }
}

#[test]
fn stops_waiting_when_told() {
    assert_eq!(wait(async { 1 }), 1);
    assert_eq!(wait_while(std::future::pending::<()>(), || false), None);
}
