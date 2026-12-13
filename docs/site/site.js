// Scroll walkthrough: the "assemble" story drives transforms from scroll progress,
// the "walk" swaps the sticky screenshot as each step reaches the middle of the view.
(function () {
  "use strict";
  var reduce = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
  var clamp = function (v) { return Math.max(0, Math.min(1, v)); };
  var ease = function (t) { t = clamp(t); return t < 0.5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2; };
  var span = function (p, a, b) { return ease((p - a) / (b - a)); };

  // Pure: everything the assemble scene shows at scroll progress p (0..1).
  function look(p) {
    var gather = span(p, 0.02, 0.32);
    var explode = span(p, 0.4, 0.68) * (1 - span(p, 0.8, 0.95));
    return { gather: gather, explode: explode };
  }
  window.anytopdfLook = look;

  var section = document.getElementById("assemble");
  var scene = document.getElementById("scene");
  var cards = Array.prototype.slice.call(document.querySelectorAll(".card"));
  var layers = { text: document.querySelector(".layer-text"), index: document.querySelector(".layer-index") };
  var labs = Array.prototype.slice.call(document.querySelectorAll(".lab"));
  var captions = Array.prototype.slice.call(document.querySelectorAll(".captions li"));
  var from = cards.map(function (c) { return c.getAttribute("data-from").split(",").map(Number); });

  function paint() {
    var rect = section.getBoundingClientRect();
    var p = clamp(-rect.top / Math.max(1, rect.height - window.innerHeight));
    var s = look(p);
    var g = s.gather, e = s.explode;
    var n = cards.length;
    cards.forEach(function (card, i) {
      var k = n - 1 - i; // 0 = top of the stack
      var f = from[i];
      var x = f[0] * (1 - g), y = f[1] * (1 - g), r = f[2] * (1 - g);
      var z = -k * 12 - e * (60 + k * 30);
      card.style.transform = "translate3d(calc(" + x + "vw + " + (k * 5 * g) + "px), calc(" + y + "vh - " +
        (k * 5 * g) + "px), " + z + "px) rotate(" + r + "deg) scale(" + (0.82 + 0.18 * g) + ")";
      card.style.opacity = k === 0 ? 1 : String(1 - e * 0.8);
      card.querySelector("figcaption").style.opacity = String(1 - g);
    });
    scene.style.transform = "rotateX(" + e * 52 + "deg) rotateZ(" + -e * 32 + "deg)";
    layers.text.style.transform = "translateZ(" + e * 150 + "px)";
    layers.text.style.opacity = String(e);
    layers.index.style.transform = "translateZ(" + e * 300 + "px) scale(" + (0.9 + 0.1 * e) + ")";
    layers.index.style.opacity = String(e * 0.95);
    labs.forEach(function (lab) { lab.style.opacity = String(clamp((e - 0.6) / 0.4)); });
    var on = 0;
    captions.forEach(function (li, i) { if (p >= Number(li.getAttribute("data-at"))) on = i; });
    captions.forEach(function (li, i) { li.classList.toggle("on", i === on); });
  }

  if (!reduce) {
    var queued = false;
    var request = function () {
      if (!queued) { queued = true; window.requestAnimationFrame(function () { queued = false; paint(); }); }
    };
    window.addEventListener("scroll", request, { passive: true });
    window.addEventListener("resize", request);
    paint();
  }

  // Walk: one step at a time.
  var steps = Array.prototype.slice.call(document.querySelectorAll(".step"));
  var shots = Array.prototype.slice.call(document.querySelectorAll(".frame img"));
  var dots = document.querySelector(".dots");
  steps.forEach(function () { dots.appendChild(document.createElement("li")); });
  var dotItems = Array.prototype.slice.call(dots.children);
  function activate(index) {
    var shot = steps[index].getAttribute("data-shot");
    steps.forEach(function (s, i) { s.classList.toggle("on", i === index); });
    dotItems.forEach(function (d, i) { d.classList.toggle("on", i === index); });
    shots.forEach(function (img) { img.classList.toggle("on", img.getAttribute("data-shot") === shot); });
  }
  activate(0);
  if ("IntersectionObserver" in window) {
    var observer = new IntersectionObserver(function (entries) {
      entries.forEach(function (entry) {
        if (entry.isIntersecting) activate(steps.indexOf(entry.target));
      });
    }, { rootMargin: "-45% 0px -45% 0px" });
    steps.forEach(function (s) { observer.observe(s); });
  }
})();
