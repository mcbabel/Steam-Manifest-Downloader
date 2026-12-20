(function () {
  const buttons = document.querySelectorAll('[data-stable-download]');
  const terminal = document.querySelectorAll('[data-terminal-download]');
  const ua = navigator.userAgent;
  const mobile = /Android|iPhone|iPad|iPod|Windows Phone|CrOS/i.test(ua) ||
    (/Macintosh/i.test(ua) && navigator.maxTouchPoints > 1);

  let suffix;
  if (!mobile) {
    if (/Windows/i.test(ua) && !/i686|Windows NT [\d.]+; x86[;)]/i.test(ua)) {
      suffix = '_x64-setup.exe';
    } else if (/Linux/i.test(ua) && /x86_64|amd64/i.test(ua)) {
      suffix = '_amd64.AppImage';
    } else if (/Macintosh|Mac OS X/i.test(ua)) {
      suffix = '_macos-universal.dmg';
    }
  }
  if (!terminal.length && (!buttons.length || !suffix)) return;

  fetch('https://api.github.com/repos/MCbabel/Steam-Manifest-Downloader/releases/latest')
    .then(response => {
      if (!response.ok) throw new Error('Release lookup failed');
      return response.json();
    })
    .then(release => {
      if (release.draft || release.prerelease || !Array.isArray(release.assets)) return;
      const tag = release.tag_name;
      if (!/^v\d+\.\d+\.\d+$/.test(tag)) return;
      const version = tag.slice(1);
      const base = 'https://github.com/MCbabel/Steam-Manifest-Downloader/releases/download/' + tag + '/';
      function downloadUrl(name) {
        const url = base + name;
        return release.assets.some(file => file && file.state === 'uploaded' && file.name === name &&
          typeof file.browser_download_url === 'string' && file.browser_download_url.toLowerCase() === url.toLowerCase()) ? url : null;
      }

      const platforms = { linux: 'linux-x64', windows: 'windows-x64.exe', macos: 'macos-universal.tar.gz' };
      terminal.forEach(link => {
        const platform = platforms[link.dataset.terminalDownload];
        const url = downloadUrl('Steam-Manifest-Downloader-Terminal_' + version + '_' + platform);
        if (url) link.href = url;
      });
      if (!suffix) return;
      const filename = '_' + version + suffix;
      const url = downloadUrl('Steam.Manifest.Downloader' + filename) ||
        downloadUrl('Steam-Manifest-Downloader' + filename);
      if (!url) return;
      buttons.forEach(button => {
        button.href = url;
        button.textContent = 'Download ' + version;
      });
    })
    .catch(() => {});
})();
