self.addEventListener('install', () => self.skipWaiting());
self.addEventListener('activate', (event) => event.waitUntil(self.clients.claim()));
self.addEventListener('fetch', () => {});

self.addEventListener('push', (event) => {
	const fallback = { title: 'news alert', body: 'open the reader for details', url: '/' };
	event.waitUntil(
		fetch('/alerts/latest', { credentials: 'include', cache: 'no-store' })
			.then((r) => (r.ok ? r.json() : fallback))
			.catch(() => fallback)
			.then((alert) =>
				self.registration.showNotification(alert.title || fallback.title, {
					body: alert.body || fallback.body,
					data: { url: alert.url || '/' },
					tag: 'news-alert',
					renotify: true
				})
			)
	);
});

self.addEventListener('notificationclick', (event) => {
	event.notification.close();
	const url = (event.notification.data && event.notification.data.url) || '/';
	event.waitUntil(self.clients.openWindow(url));
});
