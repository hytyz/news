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

	document.addEventListener('submit', function (e) {
		var form = e.target;
		var mode = form.getAttribute('data-card');
		if (mode !== 'remove' && mode !== 'replace') return;
		e.preventDefault();
		var card = form.closest('.card');
		fetch(form.action, {
			method: 'POST',
			body: new FormData(form),
			headers: { 'X-Requested-With': 'fetch', 'X-Card': mode }
		})
			.then(function (r) {
				if (!r.ok) throw new Error(r.status);
				return r.status === 204 ? '' : r.text();
			})
			.then(function (html) {
				if (!card) return;
				if (html && html.trim()) {
					card.insertAdjacentHTML('afterend', html);
				}
				card.remove();
			})
			.catch(function () {
				form.submit();
			});
	});

	document.addEventListener('submit', function (e) {
		var form = e.target;
		if (!form.hasAttribute('data-toggle')) return;
		e.preventDefault();
		var btn = form.querySelector('button');
		if (btn) btn.disabled = true;
		fetch(form.action, { method: 'POST', body: new FormData(form), headers: { 'X-Requested-With': 'fetch' } })
			.then(function (r) {
				if (!r.ok) throw new Error(r.status);
				return r.text();
			})
			.then(function (state) {
				if (btn) btn.setAttribute('aria-pressed', state.trim() === 'on' ? 'true' : 'false');
			})
			.catch(function () {
				form.submit();
			})
			.finally(function () {
				if (btn) btn.disabled = false;
			});
	});

	document.addEventListener('click', function (e) {
		var closer = e.target.closest('[data-close]');
		if (!closer) return;
		var dialog = closer.closest('dialog');
		if (dialog) dialog.close();
	});

	var dwellTarget = document.querySelector('[data-dwell]');
	if (dwellTarget && navigator.sendBeacon) {
		var visibleMs = 0;
		var followed = false;
		var shownAt = document.visibilityState === 'visible' ? Date.now() : 0;
		var report = function (closed) {
			if (shownAt) {
				visibleMs += Date.now() - shownAt;
				shownAt = 0;
			}
			var data = new FormData();
			data.append('ms', String(visibleMs));
			data.append('closed', closed ? '1' : '0');
			data.append('followed', followed ? '1' : '0');
			navigator.sendBeacon(dwellTarget.getAttribute('data-dwell'), data);
		};
		dwellTarget.addEventListener('click', function (e) {
			if (e.target.closest('a[href]')) followed = true;
		});
		document.addEventListener('visibilitychange', function () {
			if (document.visibilityState === 'hidden') {
				report(false);
			} else {
				shownAt = Date.now();
			}
		});
		window.addEventListener('pagehide', function () {
			report(true);
		});
	}

	document.addEventListener('click', function (e) {
		var opener = e.target.closest('[data-open]');
		if (!opener) return;
		var dialog = document.getElementById(opener.getAttribute('data-open'));
		if (dialog && dialog.showModal) dialog.showModal();
	});

	document.addEventListener('change', function (e) {
		var form = e.target.closest('form.label-form');
		if (!form) return;
		var data = new FormData(form);
		if (!data.get('category') || !data.get('importance') || !data.get('content_type')) return;
		var row = form.closest('.label-row');
		fetch(form.action, { method: 'POST', body: data, headers: { 'X-Requested-With': 'fetch' } }).then(function (r) {
			if (!r.ok || !row) return;
			var counter = document.getElementById('labelled-count');
			if (!row.classList.contains('labelled') && counter) {
				counter.textContent = String(Number(counter.textContent) + 1);
			}
			row.classList.add('labelled');
		});
	});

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
