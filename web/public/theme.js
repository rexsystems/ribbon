// Runs before the first paint: the light or dark theme, and the panel's look from the last visit.
(function () {
  var root = document.documentElement;
  var look = null;
  try {
    look = JSON.parse(localStorage.getItem('rx-look'));
  } catch (e) {}
  try {
    var mode = look && look.mode;
    var t = mode === 'dark' || mode === 'light' ? mode : mode === 'system' ? null : localStorage.getItem('rx-theme');
    if (t !== 'light' && t !== 'dark') t = matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
    root.dataset.theme = t;
  } catch (e) {}
  if (!look || typeof look.css !== 'string') return;
  for (var k in look.data) root.dataset[k] = look.data[k];
  var s = document.createElement('style');
  s.id = 'rx-look';
  s.textContent = look.css;
  document.head.appendChild(s);
})();
