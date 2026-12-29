# What the page can do

Everything the page before this one could do. It was removed when every line was ticked: the page can do it and a test
covers it. What is new comes in here as well.

## Frame

- [x] Name of the program and version of the server (`/echo`)
- [x] List of torrents, asked for every second; a message if the server does not answer
- [x] Look: light, dark, as the system (`themeMode`)
- [x] Seven languages, chosen from a menu, found out by the browser at first
- [x] Categories: all, films, series, music, other, uncategorized, and unknown ones; remembered (`category`)
- [x] Narrow screens: a bar at the bottom; safe areas of phones; the height of iOS (these two have no test)
- [x] Installed page (`site.webmanifest`); a guide how to install it on iOS, shown until it is closed (`pwaNotificationIsClosed`)
- [x] Opened with a link: `?torrent=`, `share_url`, `share_text`, `share_title`, `web+` schemes, `.torrent` files of the system
- [x] Works in a sub-folder and with a host given at build time. The analytics of the old page are left out

## List of torrents

- [x] Card: poster, title with year and resolution, category, state (5 of them), size, speed, peers
- [x] Search by title and name; "nothing found"; no torrents yet: add the first one
- [x] Order: newest first or by name (`isSortedByName`)
- [x] Select several, select all, drop, delete after a question
- [x] Playlist of what is shown: open in a player, download, copy the link
- [x] Card: details, play, drop, delete after a question, edit by the poster, VLC button if it is switched on
- [x] Play: file at once, menu of episodes with marks "viewed", choice of the sound, waits for files of a new torrent
- [x] Play does what is chosen in the settings: player of the page, another program, copy the link
- [x] No Play button where nothing can be played: a playlist instead
- [x] Continue watching: list of up to 10 with removal, and a button on the poster with the time

## Details

- [x] Poster, title, original name; speeds, peers, size, state, category
- [x] Chart of the speed of 3 minutes next to the bit rate; loaded ahead in seconds
- [x] Cache: how full, map of the pieces, large view with number and length of pieces, priorities (`isSnakeDebugMode`)
- [x] What TMDB knows about the film, with a key for it: picture, description, rating, actors and more
- [x] The whole cache in a window of its own; what the letters of the priorities mean
- [x] Playlists: full, from the latest file; name of the latest file
- [x] Remove marks "viewed", reset the torrent, copy the magnet link
- [x] Files that can be played: seasons, episode, resolution, size, mark "viewed", filter by name, only not viewed
- [x] File: preload, play, external players, open link, copy link, play from here, info
- [x] All files as a tree: expand and collapse all, sizes, copy name or path, download
- [x] Info of a file by ffprobe: container, video, sound, subtitles
- [x] Files of a torrent without a list are asked for every 5 seconds

## Player

- [x] Plain files, HLS by GStreamer (hls.js or the browser), heartbeat and release of the task; the plain file
      if GStreamer does not know the codec
- [x] Play and pause, place, buffered part, 10 seconds back and forth, volume, mute, speed, full screen, picture in picture, download
- [x] Keys: space, left, right; controls hide by themselves; the window can be moved and changed in size
- [x] Subtitles: of the stream and files next to it; off is remembered (`isSubtitlesOff`)
- [x] Change of the sound while playing; place, speed and subtitles stay
- [x] Goes on from the remembered place, tells the server the place, marks as viewed
- [x] Google Cast
- [x] Line with speed, peers and cache; a message with a link if it cannot be played

## Add and edit

- [x] Magnet, hash, link, `torrs://`, `.torrent` files by choice or by drag and drop, several at once
- [x] Title from the source, own title, category, own link to a poster
- [x] Posters of TMDB with the choice of one, language of the search, clear, update
- [x] Already there, wrong source; "Save to the library" can be switched off
- [x] Edit title, poster and category

## Search

- [x] Torznab, RuTor and JacRed at once or one of them; same torrents joined; who did not answer;
      whether the list of RuTor is loading or missing
- [x] Categories of the tracker, more results, order (`searchSort`) and its direction
- [x] Add from the list with a poster; marks of what is there already

## Library and server

- [x] Export: JSON, magnet links, `torrs://`; import from files or text with progress
- [x] Remove all after a question
- [x] Speed test with a dial, ping, jitter
- [x] State of the server with raw `/stat` and link to the API docs; log with filter, search and what is written
- [x] About: version, links, thanks; turn off after a question, hidden where the server does not allow it

## Settings

- [x] PRO mode (`isProMode`), reset to default, save
- [x] Main: size of the cache, read ahead, preload, RAM or disk, folder, remove the cache on drop
- [x] Additional: IPv6, TCP, uTP, PEX, encryption, LPD, timeout, connections, DHT, limits, upload, port, UPnP, log,
      responsive mode, one M3U, timecode, retrackers, lists of trackers, DLNA, mDNS, name, file system, HTTPS, storage
- [x] Search: RuTor with the address and the state of its list, Torznab servers with test, JacRed with test
- [x] Application: TMDB, action of Play, players by system
- [x] Access lists with their own button and warnings
- [x] GStreamer: only in builds with it, own button
- [x] HTTPS: mode, certificate, upload, paths, regenerate, download
