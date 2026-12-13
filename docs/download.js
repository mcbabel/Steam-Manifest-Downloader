(function () {
  const buttons = document.querySelectorAll('[data-stable-download]');
  const ua = navigator.userAgent;
  if (!buttons.length || /Android|iPhone|iPad|iPod|Windows Phone|CrOS/i.test(ua)) return;
  if (/Macintosh/i.test(ua) && navigator.maxTouchPoints > 1) return;

  let suffix;
  if (/Windows/i.test(ua) && !/i686|Windows NT [\d.]+; x86[;)]/i.test(ua)) {
    suffix = '_x64-setup.exe';
  } else if (/Linux/i.test(ua) && /x86_64|amd64/i.test(ua)) {
    suffix = '_amd64.AppImage';
  } else if (/Macintosh|Mac OS X/i.test(ua)) {
    suffix = '_macos-universal.dmg';
  } else {
    return;
  }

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
      const filename = '_' + version + suffix;
      const asset = release.assets.find(file =>
        file.state === 'uploaded' && (file.name === 'Steam.Manifest.Downloader' + filename ||
          file.name === 'Steam-Manifest-Downloader' + filename)
      );
      if (!asset || !asset.browser_download_url) return;
      const url = new URL(asset.browser_download_url);
      const path = '/mcbabel/steam-manifest-downloader/releases/download/' + tag + '/' + asset.name;
      if (url.origin !== 'https://github.com' || url.pathname.toLowerCase() !== path.toLowerCase()) return;
      buttons.forEach(button => {
        button.href = url.href;
        button.textContent = 'Download ' + version;
      });
    })
    .catch(() => {});
})();
