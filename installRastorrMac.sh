#!/usr/bin/env bash
# Installs Rastorr as a service on macOS, updates, configures and removes it:
#
#   bash installRastorrMac.sh           asks what to do
#   bash installRastorrMac.sh --help    shows the commands that can be given instead
#
# It follows installTorrServerMac.sh of TorrServer (https://github.com/YouROK/TorrServer, GPL-3.0). Commands, folder and
# service are the same, so it takes over an original that was installed that way, with its settings.
# It has to work with bash 3.2, which macOS brings.
set -euo pipefail
umask 022

# another address is for tests and mirrors
REPO=${RASTORR_REPO:-https://github.com/trinity-aml/Rastorr}
# what the versions of the releases begin with
SERIES=MatriX.153.RS-
DIR=/Users/Shared/TorrServer
SERVICE=torrserver
# started when this user logs in, or together with the computer
AGENT=$HOME/Library/LaunchAgents/$SERVICE.plist
DAEMON=/Library/LaunchDaemons/$SERVICE.plist

command='' wanted='' silent='' gst=''
arch='' program='' version='' original='' system=''
port='' data='' auth='' readonly='' log='' others=()

lang=en
case ${LC_ALL:-${LC_MESSAGES:-${LANG:-}}} in ru*) lang=ru ;; esac

# --- Talking ---

# A text in the language of the user: t <English> <Russian> [values for %s]
t() {
    local text=$1
    [[ $lang != ru ]] || text=$2
    shift 2
    # shellcheck disable=SC2059
    printf "$text" "$@"
}

tell() { printf ' %s\n' "$(t "$@")"; }
say() { [[ $silent ]] || tell "$@"; }
fail() {
    printf ' %s\n' "$(t "$@")" >&2
    exit 1
}

# ask <y or n, the answer of the Enter key and of --silent> <English> <Russian> [values]
ask() {
    local default=$1 answer='' keys
    shift
    if [[ ! $silent ]]; then
        if [[ $default == y ]]; then keys=$(t 'Y/n' 'Д/н'); else keys=$(t 'y/N' 'д/Н'); fi
        printf ' %s (%s) ' "$(t "$@")" "$keys" > /dev/tty
        read -r answer < /dev/tty || true
    fi
    case ${answer:-$default} in y* | Y* | д* | Д*) return 0 ;; *) return 1 ;; esac
}

# enter <text of the Enter key> <English> <Russian>: prints what was typed
enter() {
    local default=$1 answer=''
    shift
    printf ' %s%s: ' "$(t "$@")" "${default:+ [$default]}" > /dev/tty
    read -r answer < /dev/tty || true
    echo "${answer:-$default}"
}

usage() {
    t 'Installs, updates, configures and removes Rastorr on macOS.

Commands (without one the script asks):
  -i, --install [VERSION]   install the newest version or this one, for example 1.0.9
  -u, --update              change to the newest version
  -c, --check               show the installed and the newest version
  -d, --down VERSION        change to an older version, 1.0.7 or newer
      --reconfigure         ask for port, password, read-only mode, log and the kind of start again
  -r, --remove              remove the program with all settings and torrents
  -h, --help                show this text

Options:
      --gst                 the program with GStreamer, which converts films for browsers. Install GStreamer 1.22 or
                            newer yourself. Updates stay with it
      --no-gst              back to the program without GStreamer
      --silent              ask nothing. A new installation gets port 8090, no password, no log, and starts when you
                            log in; an existing one keeps its settings
' 'Устанавливает, обновляет, настраивает и удаляет Rastorr в macOS.

Команды (без команды скрипт спросит сам):
  -i, --install [ВЕРСИЯ]    установить последнюю версию или указанную, например 1.0.9
  -u, --update              обновить до последней версии
  -c, --check               показать установленную и последнюю версии
  -d, --down ВЕРСИЯ         вернуться к более старой версии, начиная с 1.0.7
      --reconfigure         заново спросить порт, пароль, режим только для чтения, журнал и способ запуска
  -r, --remove              удалить программу вместе со всеми настройками и торрентами
  -h, --help                показать этот текст

Параметры:
      --gst                 программа с GStreamer, которая преобразует фильмы для браузеров. Сам GStreamer 1.22 или
                            новее установите отдельно. Обновления сохраняют этот вариант
      --no-gst              вернуться к программе без GStreamer
      --silent              ничего не спрашивать. Новая установка получит порт 8090, без пароля, без журнала, и будет
                            запускаться при вашем входе в систему; у существующей настройки сохранятся
'
}

# --- What is there ---

find_arch() {
    [[ $(uname) == Darwin ]] || fail 'This script is for macOS' 'Этот скрипт предназначен для macOS'
    case $(uname -m) in
        x86_64) arch=amd64 ;;
        arm64) arch=arm64 ;;
        *) fail 'There is no program for this processor (%s)' 'Для этого процессора (%s) программы нет' "$(uname -m)" ;;
    esac
}

file_name() {
    if [[ $gst == y ]]; then echo "Rastorr-gst-darwin-$arch"; else echo "Rastorr-darwin-$arch"; fi
}

version_of() { "$1" --version 2> /dev/null | awk 'NR == 1 { print $2 }'; }

# Finds the installed program and what it is configured to do.
look() {
    local kind file words=() i line plist=$DIR/$SERVICE.plist
    find_arch
    for kind in y n; do
        file=$DIR/$(gst=$kind file_name)
        [[ -s $file ]] || continue
        program=$file version=$(version_of "$file" || true)
        # without --gst and --no-gst it stays what it is
        gst=${gst:-$kind}
        break
    done
    gst=${gst:-n}
    if [[ ! $program ]]; then
        for file in "$DIR"/TorrServer-*darwin-*; do [[ ! -s $file ]] || original=$file; done
    fi
    if [[ -f $DAEMON ]]; then system=y; else system=n; fi

    port=8090 data=$DIR auth=n readonly=n log='' others=()
    [[ -f $plist ]] || return 0
    while IFS= read -r line; do words+=("$line"); done < <(
        sed -n '/<key>ProgramArguments</,/<\/array>/s/.*<string>\(.*\)<\/string>.*/\1/p' "$plist"
    )
    # the first one is the program
    for ((i = 1; i < ${#words[@]}; i++)); do
        case ${words[i]} in
            -p | --port) port=${words[++i]:-8090} ;;
            --port=*) port=${words[i]#*=} ;;
            -d | --path) data=${words[++i]:-$DIR} ;;
            --path=*) data=${words[i]#*=} ;;
            -l | --logpath) log=${words[++i]:-} ;;
            --logpath=*) log=${words[i]#*=} ;;
            -a | --httpauth) auth=y ;;
            -r | --rdb) readonly=y ;;
            # what somebody has added stays
            *) others+=("${words[i]}") ;;
        esac
    done
}

latest() {
    local url
    # this address leads to the newest release, without the limits of the API
    url=$(curl -fsSL -o /dev/null -w '%{url_effective}' --connect-timeout 10 --max-time 30 "$REPO/releases/latest") || return 1
    [[ $url == */releases/tag/?* ]] && echo "${url##*/}"
}

# The version to install: the one that was asked for, or the newest.
target() {
    case $wanted in
        '') latest || fail 'The newest version could not be found out. Is there a connection to github.com?' \
            'Не удалось узнать последнюю версию. Есть ли связь с github.com?' ;;
        MatriX.*) echo "$wanted" ;;
        *) echo "$SERIES$wanted" ;;
    esac
}

need_installed() {
    [[ $program ]] || fail 'Rastorr is not installed in %s. Install it with --install' \
        'Rastorr не установлен в %s. Установите его командой --install' "$DIR"
}

# --- Questions ---

json() { printf %s "$1" | sed 's/[\\"]/\\&/g'; }

save_account() {
    local name password
    name=$(enter admin 'User' 'Пользователь')
    password=''
    until [[ $password ]]; do password=$(enter '' 'Password' 'Пароль'); done
    mkdir -p "$data"
    (umask 077 && printf '{\n  "%s": "%s"\n}\n' "$(json "$name")" "$(json "$password")" > "$data/accs.db.new")
    mv -f "$data/accs.db.new" "$data/accs.db"
}

configure() {
    local answer
    while true; do
        answer=$(enter "$port" 'Port of the page' 'Порт страницы')
        [[ $answer =~ ^[1-9][0-9]{0,4}$ && $answer -le 65535 ]] && break
        tell 'A port is a number from 1 to 65535' 'Порт — это число от 1 до 65535'
    done
    port=$answer

    if ask $auth 'Ask for a password?' 'Спрашивать пароль?'; then
        auth=y
        if [[ ! -s $data/accs.db ]]; then
            save_account
        elif ask n 'There are accounts in %s. Replace them with a new one?' \
            'В %s уже есть пользователи. Заменить их новым?' "$data/accs.db"; then
            save_account
        fi
    else
        auth=n
    fi

    if ask $readonly 'Read-only mode, in which settings and torrents cannot be changed?' \
        'Режим только для чтения, без изменения настроек и торрентов?'; then readonly=y; else readonly=n; fi

    if ask "$([[ $log ]] && echo y || echo n)" 'Write a log to a file?' 'Записывать журнал в файл?'; then
        log=${log:-$DIR/$SERVICE.log}
    else
        log=''
    fi

    if ask $system 'Start together with the computer, before anybody logs in? That needs your password for sudo' \
        'Запускать вместе с компьютером, до входа в систему? Для этого нужен ваш пароль для sudo'; then
        system=y
    else
        system=n
    fi
}

# --- Doing it ---

# Downloads a version next to the old one, which goes on running until the new one is there and works.
download() {
    local tag=$1 name new got progress=(-sS)
    name=$(file_name) new=$DIR/$(file_name).new
    [[ $silent ]] || progress=(--progress-bar)
    say 'Downloading %s, %s' 'Загружается %s, %s' "$tag" "$name"
    if ! curl -fL "${progress[@]}" --connect-timeout 15 -o "$new" "$REPO/releases/download/$tag/$name"; then
        rm -f "$new"
        fail '%s could not be downloaded. The versions are at %s, those before 1.0.7 have other names' \
            'Не удалось скачать %s. Список версий: %s, у версий до 1.0.7 файлы называются иначе' "$tag" "$REPO/releases"
    fi
    chmod 755 "$new"
    got=$(version_of "$new") || true
    if [[ $got != "$tag" ]]; then
        got=$("$new" --version 2>&1 | head -n 3) || true
        rm -f "$new"
        fail 'The downloaded program does not work here, nothing was changed: %s' \
            'Скачанная программа здесь не работает, ничего не изменено: %s' "$got"
    fi
}

# Settings and torrents of the original, as they were before Rastorr opened them.
keep_original() {
    local copy=$DIR/before-rastorr file
    [[ $original && ! -d $copy ]] || return 0
    mkdir -p -m 700 "$copy"
    for file in "$data"/*.db "$data"/*.json; do [[ ! -f $file ]] || cp -p "$file" "$copy/"; done
    say 'TorrServer was installed here. Rastorr goes on with its settings and torrents, a copy of them is in %s' \
        'Здесь был установлен TorrServer. Rastorr продолжит с его настройками и торрентами, их копия лежит в %s' "$copy"
}

write_plist() {
    local arg options=(--port "$port" --path "$data")
    [[ $readonly == n ]] || options+=(--rdb)
    [[ ! $log ]] || options+=(--logpath "$log")
    [[ $auth == n ]] || options+=(--httpauth)
    {
        cat << EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>$SERVICE</string>
  <key>ProgramArguments</key>
  <array>
    <string>$DIR/$(file_name)</string>
EOF
        # bash 3.2 takes an empty list for an error
        for arg in "${options[@]}" ${others[@]+"${others[@]}"}; do echo "    <string>$arg</string>"; done
        cat << EOF
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <dict>
    <key>SuccessfulExit</key>
    <false/>
  </dict>
  <key>ProcessType</key>
  <string>Interactive</string>
  <key>WorkingDirectory</key>
  <string>$DIR</string>
</dict>
</plist>
EOF
    } > "$DIR/$SERVICE.plist"
}

is_running() { pgrep -f "^$DIR/[A-Za-z-]*-darwin-" > /dev/null; }

stop() {
    local i
    [[ ! -f $AGENT ]] || launchctl unload "$AGENT" 2> /dev/null || true
    [[ ! -f $DAEMON ]] || sudo launchctl unload "$DAEMON" 2> /dev/null || true
    for ((i = 0; i < 40; i++)); do
        is_running || return 0
        sleep 0.5
    done
}

# Files that a server started by the system has written belong to root.
take_files() {
    [[ $(find "$DIR" ! -user "$(id -un)" 2> /dev/null | head -n 1) ]] || return 0
    sudo chown -R "$(id -un)" "$DIR"
}

start() {
    local i
    if nc -z 127.0.0.1 "$port" 2> /dev/null; then
        fail 'Another program uses port %s. Stop it, or choose another port with --reconfigure' \
            'Порт %s занят другой программой. Остановите её или выберите другой порт командой --reconfigure' "$port"
    fi
    if [[ $system == y ]]; then
        rm -f "$AGENT"
        sudo mkdir -p "${DAEMON%/*}"
        sudo cp "$DIR/$SERVICE.plist" "$DAEMON"
        sudo chown root:wheel "$DAEMON"
        sudo chmod 644 "$DAEMON"
        sudo launchctl load -w "$DAEMON" || true
    else
        [[ ! -f $DAEMON ]] || sudo rm -f "$DAEMON"
        mkdir -p "${AGENT%/*}"
        cp "$DIR/$SERVICE.plist" "$AGENT"
        launchctl load -w "$AGENT" || true
    fi
    for ((i = 0; i < 40; i++)); do
        # any answer will do, also one that asks for a password
        ! curl -s -o /dev/null --noproxy '*' --max-time 2 "http://127.0.0.1:$port/echo" || return 0
        sleep 0.5
    done
    # with --https-only nobody answers at this port
    ! is_running || return 0
    [[ ! $log ]] || tail -n 15 "$log" >&2 || true
    fail 'Rastorr did not start. This shows why: %s' 'Rastorr не запустился. Причину покажет команда: %s' \
        "$DIR/$(file_name) --port $port --path $data"
}

address() {
    ipconfig getifaddr en0 2> /dev/null || ipconfig getifaddr en1 2> /dev/null || echo localhost
}

# Brings the installation to this version and to the settings that look, configure or the options have left.
set_up() {
    local tag=$1 name file
    name=$(file_name)
    if [[ $gst == y && ! -d /Library/Frameworks/GStreamer.framework ]] && ! command -v gst-launch-1.0 > /dev/null; then
        tell 'GStreamer is missing. Install 1.22 or newer: %s or brew install gstreamer' \
            'Не найден GStreamer. Установите 1.22 или новее: %s или brew install gstreamer' \
            'https://gstreamer.freedesktop.org/download/'
    fi
    mkdir -p "$DIR"
    [[ -w $DIR ]] || take_files
    if [[ $program != "$DIR/$name" || $version != "$tag" ]]; then
        download "$tag"
        stop
        mv -f "$DIR/$name.new" "$DIR/$name"
        for file in "$DIR"/Rastorr-*darwin-*; do [[ $file == "$DIR/$name" ]] || rm -f "$file"; done
    fi
    stop
    take_files
    keep_original
    write_plist
    start
    tell 'Rastorr %s works, the page is at http://%s:%s' 'Rastorr %s работает, страница: http://%s:%s' \
        "$tag" "$(address)" "$port"
}

# --- Commands ---

install() {
    local tag first=''
    look
    [[ $program || $original ]] || first=1
    tag=$(target) || exit 1
    [[ ! $program ]] || say 'Installed: %s' 'Установлено: %s' "$version"
    say 'To be installed: %s' 'Будет установлено: %s' "$tag"
    if [[ ! $silent ]]; then
        if ask $gst 'Install the program with GStreamer? It converts films that browsers cannot play' \
            'Установить программу с GStreamer? Она преобразует фильмы, которые браузер не умеет показывать'; then
            gst=y
        else
            gst=n
        fi
        if [[ $first ]] || ask n 'Change the settings of the service (port, password, log)?' \
            'Изменить настройки службы (порт, пароль, журнал)?'; then configure; fi
    fi
    set_up "$tag"
}

update() {
    local tag
    look
    need_installed
    tag=$(target) || exit 1
    if [[ $version == "$tag" && $program == "$DIR/$(file_name)" ]]; then
        tell '%s is installed already' '%s уже установлена' "$tag"
        return
    fi
    say '%s is replaced by %s' '%s заменяется на %s' "$version" "$tag"
    set_up "$tag"
}

check() {
    local tag
    look
    need_installed
    tag=$(target) || exit 1
    tell 'Installed: %s, newest: %s' 'Установлено: %s, последняя: %s' "$version" "$tag"
}

reconfigure() {
    look
    need_installed
    [[ $silent ]] || configure
    set_up "$version"
}

remove() {
    [[ -d $DIR ]] || fail 'There is nothing in %s' 'В %s ничего нет' "$DIR"
    tell 'This deletes %s with the program, all settings and torrents' \
        'Будет удалена папка %s с программой, всеми настройками и торрентами' "$DIR"
    if [[ ! $silent ]] && ! ask n 'Delete it?' 'Удалить?'; then return; fi
    stop
    rm -f "$AGENT"
    [[ ! -f $DAEMON ]] || sudo rm -f "$DAEMON"
    rm -rf "$DIR" 2> /dev/null || sudo rm -rf "$DIR"
    tell 'Rastorr is removed' 'Rastorr удалён'
}

interactive() {
    local answer
    echo
    answer=$(enter "$([[ $lang == ru ]] && echo 2 || echo 1)" '1 - English, 2 - Русский' '1 - English, 2 - Русский')
    if [[ $answer == 2 ]]; then lang=ru; else lang=en; fi
    tell 'Rastorr for macOS: installation and settings' 'Rastorr для macOS: установка и настройка'
    answer=$(enter "$(t y д)" 'Install, update or configure? Delete removes the program (y/n/Delete)' \
        'Установить, обновить или настроить? Для удаления введите Удалить (д/н/Удалить)')
    case $answer in
        [Dd]elete | DELETE | удалить | Удалить | УДАЛИТЬ) remove ;;
        y* | Y* | д* | Д*) install ;;
    esac
}

is_version() { [[ ${1:-} =~ ^(MatriX\.[0-9]+\.RS-)?[0-9]+\.[0-9]+\.[0-9]+$ ]]; }

main() {
    while [[ $# -gt 0 ]]; do
        case $1 in
            -i | --install | install)
                command=install
                if is_version "${2:-}"; then wanted=$2; shift; fi ;;
            -u | --update | update) command=update ;;
            -c | --check | check) command=check ;;
            -d | --down | down)
                command=update
                is_version "${2:-}" || fail '--down needs a version, for example 1.0.9' 'Для --down нужна версия, например 1.0.9'
                wanted=$2
                shift ;;
            --reconfigure | reconfigure) command=reconfigure ;;
            -r | --remove | remove) command=remove ;;
            -h | --help | help) usage; return ;;
            --gst) gst=y ;;
            --no-gst) gst=n ;;
            --silent) silent=1 ;;
            *) usage >&2; fail 'Unknown: %s' 'Неизвестно: %s' "$1" ;;
        esac
        shift
    done
    [[ $EUID -ne 0 ]] || fail 'Start the script without sudo. It asks for the password itself if it needs it' \
        'Запустите скрипт без sudo. Если понадобится пароль, он спросит сам'
    if ! (: < /dev/tty) 2> /dev/null; then
        [[ $command ]] || fail 'Nobody can be asked here. Add a command, for example --install --silent' \
            'Здесь некого спросить. Добавьте команду, например --install --silent'
        silent=1
    fi
    "${command:-interactive}"
}

# in one line at the end: a script that was cut short does nothing, and no other program reads the rest of it
main "$@"; exit
