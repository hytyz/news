(function () {
	function currentTheme() {
		var attr = document.documentElement.getAttribute('data-theme');
		if (attr === 'light' || attr === 'dark') return attr;
		return window.matchMedia('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
	}

	var toggle = document.getElementById('theme-toggle');
	if (toggle) {
		toggle.checked = currentTheme() === 'light';
		toggle.addEventListener('change', function () {
			var next = toggle.checked ? 'light' : 'dark';
			document.documentElement.setAttribute('data-theme', next);
			try {
				localStorage.setItem('theme', next);
			} catch (e) {}
		});
	}

	document.addEventListener('click', function (e) {
		var btn = e.target.closest('[data-copy]');
		if (!btn || !navigator.clipboard) return;
		navigator.clipboard.writeText(btn.getAttribute('data-copy')).then(function () {
			var label = btn.textContent;
			btn.textContent = 'copied';
			setTimeout(function () {
				btn.textContent = label;
			}, 1500);
		});
	});

	if ('serviceWorker' in navigator) {
		navigator.serviceWorker.register('/sw.js').catch(function () {});
	}
})();
