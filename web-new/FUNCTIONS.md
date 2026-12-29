# What the page can do

The list for the new page: everything the old one (`web/`) can do. A line is ticked when the new page can do it and a
test covers it. The old page stays until every line is ticked.

## Frame

- [ ] Name of the program and version of the server (`/echo`)
- [ ] List of torrents, asked for every second; a message if the server does not answer
- [ ] Look: light, dark, as the system (`themeMode`)
- [ ] Seven languages, chosen from a menu, found out by the browser at first
- [ ] Categories: all, films, series, music, other, uncategorized, and unknown ones; remembered (`category`)
- [ ] Narrow screens: a bar at the bottom; safe areas of phones; the height of iOS
- [ ] Installed page (`site.webmanifest`); a guide how to install it on iOS, shown until it is closed (`pwaNotificationIsClosed`)
- [ ] Opened with a link: `?torrent=`, `share_url`, `share_text`, `share_title`, `web+` schemes, `.torrent` files of the system
- [ ] Works in a sub-folder and with a host given at build time; analytics block of the old `index.html` to be decided on

## List of torrents

- [ ] Card: poster, title with year and resolution, category, state (5 of them), size, speed, peers
- [ ] Search by title and name; "nothing found"; no torrents yet: add the first one
- [ ] Order: newest first or by name (`isSortedByName`)
- [ ] Select several, select all, drop, delete after a question
- [ ] Playlist of what is shown: open in a player, download, copy the link
- [ ] Card: details, play, drop, delete after a question, edit by the poster, VLC button if it is switched on
- [ ] Play: file at once, menu of episodes with marks "viewed", choice of the sound, waits for files of a new torrent
- [ ] Play does what is chosen in the settings: player of the page, another program, copy the link
- [ ] No Play button where nothing can be played: a playlist instead
- [ ] Continue watching: list of up to 10 with removal, and a button on the poster with the time

## Details

- [ ] Poster, title, original name; speeds, peers, size, state, category
- [ ] Chart of the speed of 3 minutes next to the bit rate; loaded ahead in seconds
- [ ] Cache: how full, map of the pieces, large view with number and length of pieces, priorities (`isSnakeDebugMode`)
- [ ] Playlists: full, from the latest file; name of the latest file
- [ ] Remove marks "viewed", reset the torrent, copy the magnet link
- [ ] Files that can be played: seasons, episode, resolution, size, mark "viewed", filter by name, only not viewed
- [ ] File: preload, play, external players, open link, copy link, play from here, info
- [ ] All files as a tree: expand and collapse all, sizes, copy name or path, download
- [ ] Info of a file by ffprobe: container, video, sound, subtitles
- [ ] Files of a torrent without a list are asked for every 5 seconds

## Player

- [ ] Plain files, HLS by GStreamer (hls.js or the browser), heartbeat and release of the task
- [ ] Play and pause, place, buffered part, 10 seconds back and forth, volume, mute, speed, full screen, picture in picture, download
- [ ] Keys: space, left, right; controls hide by themselves; the window can be moved and changed in size
- [ ] Subtitles: of the stream and files next to it; off is remembered (`isSubtitlesOff`)
- [ ] Change of the sound while playing; place, speed and subtitles stay
- [ ] Goes on from the remembered place, tells the server the place, marks as viewed
- [ ] Google Cast
- [ ] Line with speed, peers and cache; a message with a link if it cannot be played

## Add and edit

- [ ] Magnet, hash, link, `torrs://`, `.torrent` files by choice or by drag and drop, several at once
- [ ] Title from the source, own title, category, own link to a poster
- [ ] Posters of TMDB with the choice of one, language of the search, clear, update
- [ ] Already there, wrong source; "Save to the library" can be switched off
- [ ] Edit title, poster and category

## Search

- [ ] Torznab, RuTor and JacRed at once or one of them; same torrents joined; who did not answer
- [ ] Categories of the tracker, more results, order (`searchSort`) and its direction
- [ ] Add from the list with a poster; marks of what is there already

## Library and server

- [ ] Export: JSON, magnet links, `torrs://`; import from files or text with progress
- [ ] Remove all after a question
- [ ] Speed test with a dial, ping, jitter
- [ ] State of the server with raw `/stat` and link to the API docs; log with filter, search and what is written
- [ ] About: version, links, thanks; turn off after a question, hidden where the server does not allow it

## Settings

- [ ] PRO mode (`isProMode`), reset to default, save
- [ ] Main: size of the cache, read ahead, preload, RAM or disk, folder, remove the cache on drop
- [ ] Additional: IPv6, TCP, uTP, PEX, encryption, LPD, timeout, connections, DHT, limits, upload, port, UPnP, log,
      responsive mode, one M3U, timecode, retrackers, lists of trackers, DLNA, mDNS, name, file system, HTTPS, storage
- [ ] Search: RuTor, Torznab servers with test, JacRed with test
- [ ] Application: TMDB, action of Play, players by system
- [ ] Access lists with their own button and warnings
- [ ] GStreamer: only in builds with it, own button
- [ ] HTTPS: mode, certificate, upload, paths, regenerate, download
