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

	if ('serviceWorker' in navigator) {
		navigator.serviceWorker.register('/sw.js').catch(function () {});
	}
})();
