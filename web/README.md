# TorrServer-RS web client

React, TypeScript and Vite, with styles of its own. `FUNCTIONS.md` lists everything the page can do.

    npm ci            # once
    npm start         # http://localhost:3000, asks a server on this computer
    npm test
    npm run types
    npm run lint      # `npm run format` corrects the layout of the code
    npm run build     # into `build/`, which `cargo build` puts into the server

With another server: `VITE_SERVER_HOST=http://192.168.78.4:8090 npm start`. A page that is built with this
variable always asks that server; without it, the one it comes from, also in a folder of a proxy.

## Where things are

- `src/brand.ts`, `src/styles/tokens.css`, `index.html`, `public/`: name, colours, icons
- `src/lib/`: everything without a look, such as requests, players, history
- `src/ui/`: the parts that all views share
- `src/features/`: the views
- `src/locales/`: the texts. A test looks whether all languages have the same ones

Browsers of TVs are old and never updated. `vite.config.ts` says which ones the code is compiled for,
`src/polyfills.ts` has what they do not know. In the styles there is no `gap` in flex boxes and no
`aspect-ratio`, and there is a simpler value before `clamp()`.

## Google Cast

The button in the player sends the film to a device on the network, without converting it. It uses the
[Web Sender SDK](https://developers.google.com/cast/docs/web_sender/integrate) and the Default Media Receiver.
The SDK is loaded from Google, only when a player is opened, and only over HTTPS or on `localhost`: browsers
allow it nowhere else.

The device has to reach the address of the film: `localhost`, a password in the address or a certificate that
the device does not trust do not work. MP4, WebM, Ogg and HLS can be sent; what is in them has to be known to
the device. The film stops here once the device plays it, and the controls are those of the device. Closing
the player leaves the device playing.

## Pictures for the installed page

`npx pwa-asset-generator public/logo.png public -m public/site.webmanifest -p "calc(50vh - 25%) calc(50vw - 25%)" -b "linear-gradient(135deg, rgb(50,54,55), rgb(84,90,94))" -q 100 -i index.html -f`
