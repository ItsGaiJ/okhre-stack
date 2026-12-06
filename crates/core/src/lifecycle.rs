// SPDX-License-Identifier: GPL-3.0-or-later

//! The supervisor's per-service state machine, free of I/O so it can be tested
//! with a fake clock. The agent feeds it [`Input`]s and carries out the
//! returned [`Effect`].

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const READY_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Mailpit and RustFS log every refused probe while they start.
pub const HTTP_READY_POLL_INTERVAL: Duration = Duration::from_secs(1);
/// A project's process counts as started once it ran this long.
pub const PROCESS_READY_AFTER: Duration = Duration::from_secs(2);
pub const READY_TIMEOUT: Duration = Duration::from_secs(10);
/// The first start of an executable since the agent started: after a reboot
/// or an update, Windows Defender scans it before it runs.
pub const FIRST_READY_TIMEOUT: Duration = Duration::from_secs(30);
pub const HEALTH_INTERVAL: Duration = Duration::from_secs(5);
pub const HEALTH_FAILURES_BEFORE_RESTART: u32 = 3;
pub const STOP_TIMEOUT: Duration = Duration::from_secs(10);
pub const CRASH_WINDOW: Duration = Duration::from_secs(120);
pub const CRASHES_BEFORE_FAILED: usize = 5;
/// Time in `running` after which earlier crashes are forgiven.
pub const STABLE_AFTER: Duration = Duration::from_secs(60);
const BACKOFF_STEPS: [u64; 6] = [1, 2, 4, 8, 16, 30];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServiceState {
    Stopped,
    Starting,
    Running,
    Backoff,
    Stopping,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    StartRequested,
    StopRequested,
    /// The service's port accepted a TCP connection while starting.
    Ready,
    StartTimedOut,
    /// The process exited, for any reason.
    Exited,
    /// A project's process exited and is not to be restarted.
    Finished,
    /// A project's process with `restart = "always"` exited with 0: it
    /// starts again at once, unless it had not yet started.
    Rerun,
    /// Not spawned: something it needs is missing or taken (a port another
    /// program holds). Not a crash: no retry until the next start.
    CannotStart,
    HealthPassed,
    HealthFailed,
    BackoffElapsed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    None,
    Spawn,
    /// Ask the process to stop (nginx `-s quit`); kill after [`STOP_TIMEOUT`].
    StopGracefully,
    /// Terminate the process now, then wait the given delay.
    KillThenBackoff(Duration),
    /// Wait the given delay; the process is already gone.
    Backoff(Duration),
    /// Terminate the process now if one is left; the service gave up.
    KillThenFail,
    /// Terminate the process now (stop requested while it was not ready).
    Kill,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Rejected {
    #[error("service is already running")]
    AlreadyRunning,
}

#[derive(Debug, Clone)]
pub struct Lifecycle {
    state: ServiceState,
    restarts: u32,
    /// Crashes since the service last stayed up for [`STABLE_AFTER`]; picks the backoff step.
    consecutive_crashes: u32,
    recent_crashes: VecDeque<Instant>,
    running_since: Option<Instant>,
    health_failures: u32,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Self::new()
    }
}

impl Lifecycle {
    pub fn new() -> Self {
        Lifecycle {
            state: ServiceState::Stopped,
            restarts: 0,
            consecutive_crashes: 0,
            recent_crashes: VecDeque::new(),
            running_since: None,
            health_failures: 0,
        }
    }

    pub fn state(&self) -> ServiceState {
        self.state
    }

    /// Number of automatic restarts after a crash since the agent started.
    pub fn restarts(&self) -> u32 {
        self.restarts
    }

    /// Applies `input` and returns what the caller must do. Inputs that do not
    /// apply to the current state (a late health result, say) change nothing.
    pub fn handle(&mut self, input: Input, now: Instant) -> Result<Effect, Rejected> {
        use Input::*;
        use ServiceState::*;

        let effect = match (self.state, input) {
            (Stopped, StartRequested) => self.start(),
            (Failed, StartRequested) => {
                self.consecutive_crashes = 0;
                self.recent_crashes.clear();
                self.start()
            }
            (Starting | Running | Backoff | Stopping, StartRequested) => {
                return Err(Rejected::AlreadyRunning);
            }

            (Starting, Ready) => {
                self.state = Running;
                self.running_since = Some(now);
                self.health_failures = 0;
                Effect::None
            }
            (Starting, StartTimedOut) => self.crash(now, true),
            (Starting, CannotStart) => {
                self.state = Failed;
                self.running_since = None;
                Effect::None
            }
            (Starting | Running, Exited) => self.crash(now, false),
            (Starting | Running, Finished) => {
                self.state = Stopped;
                self.running_since = None;
                Effect::None
            }
            // An exit before it counted as started would otherwise restart
            // without a pause, as often as it can.
            (Starting, Rerun) => self.crash(now, false),
            (Running, Rerun) => {
                self.restarts += 1;
                self.start()
            }

            (Running, HealthPassed) => {
                self.health_failures = 0;
                Effect::None
            }
            (Running, HealthFailed) => {
                self.health_failures += 1;
                if self.health_failures >= HEALTH_FAILURES_BEFORE_RESTART {
                    self.crash(now, true)
                } else {
                    Effect::None
                }
            }

            (Backoff, BackoffElapsed) => {
                self.restarts += 1;
                self.start()
            }

            (Running, StopRequested) => {
                self.state = Stopping;
                Effect::StopGracefully
            }
            (Starting, StopRequested) => {
                self.state = Stopping;
                Effect::Kill
            }
            (Backoff | Failed, StopRequested) => {
                self.state = Stopped;
                Effect::None
            }
            (Stopping, Exited) => {
                self.state = Stopped;
                self.running_since = None;
                Effect::None
            }

            _ => Effect::None,
        };
        Ok(effect)
    }

    fn start(&mut self) -> Effect {
        self.state = ServiceState::Starting;
        self.running_since = None;
        Effect::Spawn
    }

    fn crash(&mut self, now: Instant, still_alive: bool) -> Effect {
        if self
            .running_since
            .is_some_and(|since| now.duration_since(since) >= STABLE_AFTER)
        {
            self.consecutive_crashes = 0;
            self.recent_crashes.clear();
        }
        self.running_since = None;
        self.consecutive_crashes += 1;
        self.recent_crashes.push_back(now);
        while self
            .recent_crashes
            .front()
            .is_some_and(|&t| now.duration_since(t) > CRASH_WINDOW)
        {
            self.recent_crashes.pop_front();
        }

        if self.recent_crashes.len() >= CRASHES_BEFORE_FAILED {
            self.state = ServiceState::Failed;
            return Effect::KillThenFail;
        }

        self.state = ServiceState::Backoff;
        let delay = backoff_delay(self.consecutive_crashes);
        if still_alive {
            Effect::KillThenBackoff(delay)
        } else {
            Effect::Backoff(delay)
        }
    }
}

/// 1, 2, 4, 8, 16, then 30 s for every later crash.
pub fn backoff_delay(consecutive_crashes: u32) -> Duration {
    let step = (consecutive_crashes.max(1) - 1) as usize;
    Duration::from_secs(BACKOFF_STEPS[step.min(BACKOFF_STEPS.len() - 1)])
}

/// How long a start may take: the service's own limit, else longer until
/// its executable has answered once.
pub fn ready_timeout(own: Option<Duration>, answered_before: bool) -> Duration {
    own.unwrap_or(if answered_before {
        READY_TIMEOUT
    } else {
        FIRST_READY_TIMEOUT
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use Input::*;
    use ServiceState::*;

    struct Fake {
        life: Lifecycle,
        now: Instant,
    }

    impl Fake {
        fn new() -> Self {
            Fake {
                life: Lifecycle::new(),
                now: Instant::now(),
            }
        }
        fn send(&mut self, input: Input) -> Effect {
            self.life.handle(input, self.now).unwrap()
        }
        fn wait(&mut self, secs: u64) {
            self.now += Duration::from_secs(secs);
        }
        fn running(&mut self) {
            assert_eq!(self.send(StartRequested), Effect::Spawn);
            assert_eq!(self.send(Ready), Effect::None);
            assert_eq!(self.life.state(), Running);
        }
        /// Crash while running, then let the backoff elapse.
        fn crash_and_restart(&mut self) -> Effect {
            let effect = self.send(Exited);
            if let Effect::Backoff(delay) = effect {
                self.now += delay;
                assert_eq!(self.send(BackoffElapsed), Effect::Spawn);
                self.send(Ready);
            }
            effect
        }
    }

    #[test]
    fn starts_and_becomes_running() {
        let mut f = Fake::new();
        assert_eq!(f.send(StartRequested), Effect::Spawn);
        assert_eq!(f.life.state(), Starting);
        f.send(Ready);
        assert_eq!(f.life.state(), Running);
    }

    #[test]
    fn start_while_running_is_rejected() {
        let mut f = Fake::new();
        f.running();
        assert_eq!(
            f.life.handle(StartRequested, f.now),
            Err(Rejected::AlreadyRunning)
        );
    }

    #[test]
    fn crash_backs_off_then_restarts_and_counts() {
        let mut f = Fake::new();
        f.running();
        assert_eq!(f.send(Exited), Effect::Backoff(Duration::from_secs(1)));
        assert_eq!(f.life.state(), Backoff);
        assert_eq!(f.send(BackoffElapsed), Effect::Spawn);
        assert_eq!(f.life.state(), Starting);
        assert_eq!(f.life.restarts(), 1);
    }

    #[test]
    fn backoff_doubles_and_caps_at_30s() {
        let delays: Vec<u64> = (1..=8).map(|n| backoff_delay(n).as_secs()).collect();
        assert_eq!(delays, [1, 2, 4, 8, 16, 30, 30, 30]);
        assert_eq!(backoff_delay(0).as_secs(), 1);
    }

    #[test]
    fn five_crashes_within_two_minutes_fail() {
        let mut f = Fake::new();
        f.running();
        for expected in [1, 2, 4, 8] {
            assert_eq!(
                f.crash_and_restart(),
                Effect::Backoff(Duration::from_secs(expected))
            );
        }
        assert_eq!(f.send(Exited), Effect::KillThenFail);
        assert_eq!(f.life.state(), Failed);
    }

    #[test]
    fn crashes_older_than_two_minutes_do_not_count() {
        let mut f = Fake::new();
        f.running();
        for _ in 0..4 {
            f.crash_and_restart();
            f.wait(40);
        }
        // Fifth crash at ~175 s: only three crashes fall inside the 2-minute window.
        assert!(matches!(f.send(Exited), Effect::Backoff(_)));
        assert_eq!(f.life.state(), Backoff);
    }

    #[test]
    fn sixty_seconds_running_resets_the_crash_counter() {
        let mut f = Fake::new();
        f.running();
        for _ in 0..3 {
            f.crash_and_restart();
        }
        f.wait(60);
        assert_eq!(f.send(Exited), Effect::Backoff(Duration::from_secs(1)));
    }

    #[test]
    fn start_after_failed_resets_the_counter() {
        let mut f = Fake::new();
        f.running();
        for _ in 0..5 {
            f.crash_and_restart();
        }
        assert_eq!(f.life.state(), Failed);
        assert_eq!(f.send(StartRequested), Effect::Spawn);
        f.send(Ready);
        assert_eq!(f.send(Exited), Effect::Backoff(Duration::from_secs(1)));
    }

    #[test]
    fn start_timeout_kills_and_backs_off() {
        let mut f = Fake::new();
        f.send(StartRequested);
        assert_eq!(
            f.send(StartTimedOut),
            Effect::KillThenBackoff(Duration::from_secs(1))
        );
        assert_eq!(f.life.state(), Backoff);
    }

    #[test]
    fn a_start_that_cannot_happen_fails_at_once() {
        let mut f = Fake::new();
        assert_eq!(f.send(StartRequested), Effect::Spawn);
        assert_eq!(f.send(CannotStart), Effect::None);
        assert_eq!(f.life.state(), Failed);
        assert_eq!(f.life.restarts(), 0);
        assert_eq!(f.send(StartRequested), Effect::Spawn);
    }

    #[test]
    fn exit_while_starting_backs_off() {
        let mut f = Fake::new();
        f.send(StartRequested);
        assert_eq!(f.send(Exited), Effect::Backoff(Duration::from_secs(1)));
    }

    #[test]
    fn a_process_that_finishes_stops_and_one_that_reruns_starts_at_once() {
        let mut f = Fake::new();
        f.running();
        assert_eq!(f.send(Finished), Effect::None);
        assert_eq!(f.life.state(), Stopped);

        f.running();
        assert_eq!(f.send(Rerun), Effect::Spawn);
        assert_eq!(f.life.state(), Starting);
        assert_eq!(f.life.restarts(), 1);
        assert_eq!(f.send(Rerun), Effect::Backoff(Duration::from_secs(1)));

        let mut f = Fake::new();
        f.send(StartRequested);
        assert_eq!(f.send(Finished), Effect::None);
        assert_eq!(f.life.state(), Stopped);
    }

    #[test]
    fn three_failed_health_checks_restart() {
        let mut f = Fake::new();
        f.running();
        assert_eq!(f.send(HealthFailed), Effect::None);
        assert_eq!(f.send(HealthFailed), Effect::None);
        assert_eq!(
            f.send(HealthFailed),
            Effect::KillThenBackoff(Duration::from_secs(1))
        );
    }

    #[test]
    fn a_passing_health_check_clears_failures() {
        let mut f = Fake::new();
        f.running();
        f.send(HealthFailed);
        f.send(HealthFailed);
        f.send(HealthPassed);
        assert_eq!(f.send(HealthFailed), Effect::None);
        assert_eq!(f.life.state(), Running);
    }

    #[test]
    fn graceful_stop_from_running() {
        let mut f = Fake::new();
        f.running();
        assert_eq!(f.send(StopRequested), Effect::StopGracefully);
        assert_eq!(f.life.state(), Stopping);
        // Exiting while stopping is expected, not a crash.
        assert_eq!(f.send(Exited), Effect::None);
        assert_eq!(f.life.state(), Stopped);
        assert_eq!(f.life.restarts(), 0);
    }

    #[test]
    fn stop_while_starting_kills() {
        let mut f = Fake::new();
        f.send(StartRequested);
        assert_eq!(f.send(StopRequested), Effect::Kill);
        f.send(Exited);
        assert_eq!(f.life.state(), Stopped);
    }

    #[test]
    fn stop_during_backoff_or_failed_needs_no_process() {
        let mut f = Fake::new();
        f.running();
        f.send(Exited);
        assert_eq!(f.send(StopRequested), Effect::None);
        assert_eq!(f.life.state(), Stopped);
        // A backoff timer firing after the stop must not respawn.
        assert_eq!(f.send(BackoffElapsed), Effect::None);
        assert_eq!(f.life.state(), Stopped);
    }

    #[test]
    fn late_inputs_are_ignored() {
        let mut f = Fake::new();
        assert_eq!(f.send(Ready), Effect::None);
        assert_eq!(f.send(HealthFailed), Effect::None);
        assert_eq!(f.send(StopRequested), Effect::None);
        assert_eq!(f.life.state(), Stopped);
    }

    #[test]
    fn a_first_start_may_take_longer_unless_the_service_sets_its_own_limit() {
        assert_eq!(ready_timeout(None, false), FIRST_READY_TIMEOUT);
        assert_eq!(ready_timeout(None, true), READY_TIMEOUT);
        let own = Duration::from_secs(300);
        assert_eq!(ready_timeout(Some(own), false), own);
        assert_eq!(ready_timeout(Some(own), true), own);
    }

    #[test]
    fn state_serializes_as_snake_case() {
        assert_eq!(
            serde_json::to_string(&ServiceState::Backoff).unwrap(),
            "\"backoff\""
        );
    }
}
