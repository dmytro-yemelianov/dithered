use super::*;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Counter {
    value: i64,
    seen: Vec<String>,
}

impl Service for Counter {
    fn name(&self) -> &'static str {
        "counter"
    }
    fn commands(&self) -> Vec<CommandSpec> {
        vec![
            CommandSpec::new("add", "Add n").arg("n", json!({"type": "integer"})),
            CommandSpec::new("get", "Current value").read_only(),
            CommandSpec::new("loop", "Calls itself through echo"),
            CommandSpec::new("boom", "Panics"),
            CommandSpec::new("slow_square", "Squares on a worker").arg("n", json!({"type": "integer"})),
        ]
    }
    fn handle(&mut self, cx: &mut Context<'_>, method: &str, params: Value) -> Result<Value, Error> {
        match method {
            "add" => {
                self.value += params["n"].as_i64().unwrap();
                cx.publish("counter.changed", json!({"value": self.value}));
                Ok(json!(self.value))
            }
            "get" => Ok(json!(self.value)),
            "loop" => cx.call("echo_back", json!({})),
            "boom" => panic!("boom"),
            "slow_square" => {
                let n = params["n"].as_i64().unwrap();
                cx.spawn("counter.squared", move || Ok((json!(n * n), Some(Arc::new(vec![1u8, 2, 3]) as Attachment))));
                Ok(Value::Null)
            }
            _ => unreachable!(),
        }
    }
    fn subscriptions(&self) -> Vec<&'static str> {
        vec!["echo.*"]
    }
    fn on_event(&mut self, _cx: &mut Context<'_>, event: &Event) {
        self.seen.push(event.topic.clone());
        if event.topic == "counter.squared" {
            self.value = event.data.as_i64().unwrap();
            assert_eq!(*event.get::<Vec<u8>>().unwrap(), vec![1, 2, 3]);
        }
    }
}

#[derive(Default)]
struct Echo {
    heard: Vec<i64>,
}

impl Service for Echo {
    fn name(&self) -> &'static str {
        "echo"
    }
    fn commands(&self) -> Vec<CommandSpec> {
        vec![CommandSpec::new("echo_back", "Calls counter.get"), CommandSpec::new("peek", "Typed query").read_only()]
    }
    fn handle(&mut self, cx: &mut Context<'_>, method: &str, _params: Value) -> Result<Value, Error> {
        match method {
            "echo_back" => cx.call("get", Value::Null),
            "peek" => Ok(json!(cx.query::<Counter>().map(|c| c.value))),
            _ => unreachable!(),
        }
    }
    fn subscriptions(&self) -> Vec<&'static str> {
        vec!["counter.changed"]
    }
    fn on_event(&mut self, cx: &mut Context<'_>, event: &Event) {
        self.heard.push(event.data["value"].as_i64().unwrap());
        cx.publish("echo.heard", event.data.clone());
    }
}

fn kernel() -> Kernel {
    let mut k = Kernel::new();
    k.register_supervised(Counter::default).register(Echo::default());
    k
}

#[test]
fn routes_validates_and_replies() {
    let mut k = kernel();
    assert_eq!(k.call("add", json!({"n": 2})).unwrap(), json!(2));
    assert_eq!(k.call("get", json!({})).unwrap(), json!(2));
    assert_eq!(k.call("add", json!({})).unwrap_err().code, Error::INVALID_PARAMS);
    assert_eq!(k.call("nope", json!({})).unwrap_err().code, Error::NOT_FOUND);
    let names: Vec<String> = k.describe().iter().map(|d| d["name"].as_str().unwrap().to_owned()).collect();
    assert_eq!(names, ["add", "boom", "echo_back", "get", "loop", "peek", "slow_square"]);
}

#[test]
fn events_reach_subscribers_after_the_call_and_chain() {
    let mut k = kernel();
    let rx = k.listen("echo.*");
    k.call("add", json!({"n": 5})).unwrap();
    assert_eq!(k.service::<Echo>().unwrap().heard, vec![5]);
    assert_eq!(k.service::<Counter>().unwrap().seen, vec!["echo.heard"]);
    assert_eq!(rx.try_recv().unwrap().topic, "echo.heard");
}

#[test]
fn nested_calls_work_but_reentry_is_busy() {
    let mut k = kernel();
    k.call("add", json!({"n": 7})).unwrap();
    assert_eq!(k.call("echo_back", json!({})).unwrap(), json!(7));
    assert_eq!(k.call("peek", json!({})).unwrap(), json!(7));
    let err = k.call("loop", json!({})).unwrap_err();
    assert_eq!(err.code, Error::BUSY, "{err}");
}

#[test]
fn supervisor_restarts_a_panicking_service() {
    let mut k = kernel();
    k.call("add", json!({"n": 3})).unwrap();
    let err = k.call("boom", json!({})).unwrap_err();
    assert_eq!(err.code, Error::FAILED);
    assert_eq!(err.data, Some(json!({"restarted": true})));
    assert_eq!(k.call("get", json!({})).unwrap(), json!(0), "rebuilt from the factory");
    assert_eq!(k.services(), vec![("counter", 1), ("echo", 0)]);
}

#[test]
fn job_results_come_back_as_targeted_events() {
    let mut k = kernel();
    k.call("slow_square", json!({"n": 9})).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while k.service::<Counter>().unwrap().value != 81 {
        assert!(Instant::now() < deadline, "job result never arrived");
        std::thread::sleep(Duration::from_millis(1));
        k.pump(0.0);
    }
    assert!(k.service::<Echo>().unwrap().heard.is_empty(), "job events are not broadcast");
}

#[test]
fn topic_patterns() {
    assert!(topic_matches("*", "a.b"));
    assert!(topic_matches("a.*", "a.b"));
    assert!(topic_matches("a.b", "a.b"));
    assert!(!topic_matches("a.*", "b.a"));
    assert!(!topic_matches("a.b", "a.bc"));
}

#[test]
fn deliver_hands_out_queued_events_without_a_tick() {
    let mut k = kernel();
    let rx = k.listen("echo.*");
    k.publish("echo.heard", json!({"n": 1}));
    assert!(rx.try_recv().is_err(), "queued");
    k.deliver();
    assert_eq!(rx.try_recv().unwrap().topic, "echo.heard");
}
