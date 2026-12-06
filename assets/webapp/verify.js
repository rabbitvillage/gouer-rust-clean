// 入群驗證 WebApp (步驟 9): hold the button for two seconds; the page then
// posts what Telegram signed (initData) with the challenge its address names
// (?c=<group>&n=<nonce>; a Direct Link's signed start parameter names it
// instead) and shows the answer. The words come in every language with the
// page; ?l= picks one, else the member's Telegram language, else the bot's.
(function () {
  "use strict";
  var HOLD_MS = 2000;
  var data = JSON.parse(document.getElementById("data").textContent);
  var app = window.Telegram && window.Telegram.WebApp;
  var query = new URLSearchParams(window.location.search);

  function language() {
    var chosen = query.get("l");
    if (chosen && data.texts[chosen]) {
      return chosen;
    }
    var user = app && app.initDataUnsafe && app.initDataUnsafe.user;
    var code = ((user && user.language_code) || "").toLowerCase();
    if (/^zh[-_](hant|tw|hk|mo)/.test(code)) {
      return "zh-TW";
    }
    if (code.indexOf("zh") === 0) {
      return "zh-CN";
    }
    if (code.indexOf("en") === 0) {
      return "en";
    }
    return data.texts[data.default] ? data.default : "zh-CN";
  }

  var chosen = language();
  var texts = data.texts[chosen];
  var hold = document.getElementById("hold");
  var fill = document.getElementById("fill");
  var result = document.getElementById("result");
  document.documentElement.lang = chosen;
  document.title = texts.title;
  document.getElementById("title").textContent = texts.title;
  document.getElementById("hint").textContent = texts.hint;
  document.getElementById("label").textContent = texts.hold;

  function show(text) {
    result.textContent = text;
  }
  // Opened outside Telegram: nothing signed to send.
  if (!app || !app.initData) {
    hold.disabled = true;
    show(texts.outside);
    return;
  }
  app.ready();
  app.expand();

  var holding = false;
  var started = 0;
  var frame = 0;
  var sent = false;
  var answers = {
    expired: texts.expired,
    invalid: texts.failed,
    mismatch: texts.mismatch,
    busy: texts.busy
  };

  function reset() {
    holding = false;
    window.cancelAnimationFrame(frame);
    fill.style.width = "0";
  }
  function again(text) {
    show(text);
    sent = false;
    hold.disabled = false;
    reset();
  }
  function step(now) {
    if (!holding) {
      return;
    }
    var progress = Math.max(0, Math.min(1, (now - started) / HOLD_MS));
    fill.style.width = progress * 100 + "%";
    if (progress >= 1) {
      holding = false;
      submit();
      return;
    }
    frame = window.requestAnimationFrame(step);
  }
  function begin(event) {
    if (sent || hold.disabled) {
      return;
    }
    event.preventDefault();
    holding = true;
    started = window.performance.now();
    frame = window.requestAnimationFrame(step);
  }
  function release() {
    if (holding) {
      reset();
    }
  }
  function submit() {
    sent = true;
    hold.disabled = true;
    show(texts.sending);
    window
      .fetch(new URL("verify", window.location.href), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        credentials: "omit",
        cache: "no-store",
        body: JSON.stringify({
          init_data: app.initData,
          chat: query.get("c") || "",
          nonce: query.get("n") || ""
        })
      })
      .then(function (response) {
        return response.json();
      })
      .then(function (answer) {
        if (answer.ok) {
          show(texts.done);
          try {
            app.HapticFeedback.notificationOccurred("success");
          } catch (ignored) {
            // Older Telegram versions: no haptics.
          }
          window.setTimeout(function () {
            app.close();
          }, 1500);
        } else if (answer.code === "busy") {
          again(texts.busy);
        } else {
          show(answers[answer.code] || texts.failed);
        }
      })
      .catch(function () {
        again(texts.busy);
      });
  }

  hold.addEventListener("pointerdown", begin);
  hold.addEventListener("pointerup", release);
  hold.addEventListener("pointerleave", release);
  hold.addEventListener("pointercancel", release);
  hold.addEventListener("contextmenu", function (event) {
    event.preventDefault();
  });
})();
