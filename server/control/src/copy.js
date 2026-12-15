// Sulam buyer pages: the Copy buttons, the pages' only script. Without it
// the text is still one tap to select.
document.querySelectorAll("[data-copy]").forEach(function (b) {
  var t = document.getElementById(b.getAttribute("data-copy"));
  if (!t || !navigator.clipboard) return;
  b.hidden = false;
  b.addEventListener("click", function () {
    navigator.clipboard.writeText(t.textContent).then(function () {
      var was = b.textContent;
      b.textContent = b.getAttribute("data-done");
      setTimeout(function () { b.textContent = was; }, 1500);
    });
  });
});
