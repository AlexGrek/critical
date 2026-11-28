// Pipeline prelude. Prepended to the user's script for every step evaluation.
// Talks to the host through one function, __crit_host(json) -> json, which it hides.
(function () {
  "use strict";
  const g = globalThis;
  const host = g.__crit_host;
  delete g.__crit_host;

  let inStep = false;
  const vars = {};
  const ENV_NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;
  const GIT_VARS = ["GIT_BRANCH", "GIT_COMMIT", "GIT_COMMIT_MESSAGE", "REPOSITORY_URL"];

  function call(op, args) {
    const reply = JSON.parse(host(JSON.stringify({ op: op, args: args })));
    if (reply.error !== undefined) throw new Error(reply.error);
    return reply.value;
  }

  function envValues(map, what) {
    const out = {};
    if (map === undefined || map === null) return out;
    if (typeof map !== "object" || Array.isArray(map)) throw new TypeError(what + " must be an object");
    for (const name of Object.keys(map)) {
      if (!ENV_NAME.test(name)) throw new TypeError("invalid environment variable name: " + name);
      const value = map[name];
      out[name] = value === null || value === undefined ? null : String(value);
    }
    return out;
  }

  function tail(text, max) {
    text = String(text || "").trim();
    return text.length > max ? "…" + text.slice(text.length - max) : text;
  }

  function failure(fn, command, result) {
    let reason;
    if (result.error) reason = result.error;
    else if (result.timedOut) reason = "timed out";
    else reason = "exit code " + result.exitCode;
    const detail = tail(result.stderr, 2000);
    const err = new Error(fn + "(" + JSON.stringify(tail(command, 200)) + ") failed: " + reason + (detail ? "\n" + detail : ""));
    err.result = result;
    return err;
  }

  g._PRE_SCRIPT = "";

  g.env = function env(name, value) {
    let map;
    if (typeof name === "object" && name !== null) map = name;
    else if (typeof name === "string") {
      map = {};
      map[name] = value;
    } else throw new TypeError("env() takes a name and value, or an object");
    Object.assign(vars, envValues(map, "env()"));
  };

  function shell(fn, cap, command, opts) {
    if (!inStep) throw new Error(fn + "() is only allowed inside a pipeline step function");
    if (typeof command !== "string" || command.trim() === "") throw new TypeError(fn + "() needs a command string");
    opts = opts || {};
    if (typeof opts !== "object") throw new TypeError(fn + "() options must be an object");
    if (opts.timeout !== undefined && !(Number.isInteger(opts.timeout) && opts.timeout > 0)) {
      throw new TypeError("timeout must be a positive integer number of seconds");
    }
    if (opts.runner !== undefined && !(typeof opts.runner === "string" && opts.runner.trim() !== "")) {
      throw new TypeError("runner must be a non-empty agent id string");
    }
    const env = Object.assign({}, vars, envValues(opts.env, "env option"));
    const r = call("shell", {
      function: fn,
      cap: cap,
      command: command,
      pre: String(g._PRE_SCRIPT || ""),
      env: env,
      timeout: opts.timeout === undefined ? null : opts.timeout,
      runner: opts.runner === undefined ? null : opts.runner.trim(),
    });
    const result = {
      stdout: r.stdout,
      stderr: r.stderr,
      exitCode: r.exitCode,
      timedOut: r.timedOut,
      isOk: r.exitCode === 0 && !r.timedOut && !r.error,
      error: r.error || null,
      orFail: function orFail() {
        if (!this.isOk) throw failure(fn, command, this);
        return this;
      },
    };
    if (!result.isOk && !opts.allowFailure) throw failure(fn, command, result);
    return result;
  }

  g.run = function run(command, opts) {
    return shell("run", "shell.any", command, opts);
  };

  g.bash = function bash(command, opts) {
    return shell("bash", "shell.bash", command, opts);
  };

  g.checkout = function checkout(opts) {
    if (opts !== undefined && (typeof opts !== "object" || opts === null)) {
      throw new TypeError("checkout() options must be an object");
    }
    const r = call("checkout", opts || {});
    g._PRE_SCRIPT = String(g._PRE_SCRIPT || "") + r.script;
    for (const name of GIT_VARS) {
      g[name] = r.vars[name];
      vars[name] = r.vars[name];
    }
    return Object.assign({}, r.vars);
  };

  g.require_cred = function require_cred(name) {
    if (typeof name !== "string" || name === "") throw new TypeError("require_cred() needs a credential name");
    call("require_cred", { name: name });
  };

  g.upload = function upload() {
    throw new Error("upload() is not implemented yet");
  };

  Object.defineProperty(g, "__crit_run_step", {
    value: function (name) {
      const step = g[name];
      if (typeof step !== "function") throw new Error("step " + name + " is not a top-level function");
      inStep = true;
      try {
        step();
      } finally {
        inStep = false;
      }
      return null;
    },
  });
})();
