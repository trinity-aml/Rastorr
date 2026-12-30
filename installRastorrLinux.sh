#!/usr/bin/env bash
# Installs Rastorr as a service on Linux with systemd, updates, configures and removes it:
#
#   sudo bash installRastorrLinux.sh           asks what to do
#   sudo bash installRastorrLinux.sh --help    shows the commands that can be given instead
#
# It follows installTorrServerLinux.sh of TorrServer (https://github.com/YouROK/TorrServer, GPL-3.0). Commands, folder,
# service and user are the same, so it takes over an original that was installed that way, with its settings.
set -euo pipefail
umask 022

# another address is for tests and mirrors
REPO=${RASTORR_REPO:-https://github.com/trinity-aml/Rastorr}
# what the versions of the releases begin with
SERIES=MatriX.153.RS-
DIR=/opt/torrserver
SERVICE=torrserver
SERVICE_USER=torrserver
UNITS=/usr/local/lib/systemd/system
BBR_SETTINGS=/etc/sysctl.d/90-torrserver.conf
BBR_MODULE=/etc/modules-load.d/torrserver-bbr.conf

command='' wanted='' silent='' new_user='' gst=''
arch='' program='' version='' original='' user=''
port='' data='' auth='' readonly='' log='' others='' bbr=''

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
    t 'Installs, updates, configures and removes Rastorr on Linux with systemd.

Commands (without one the script asks):
  -i, --install [VERSION]   install the newest version or this one, for example 1.0.9
  -u, --update              change to the newest version
  -c, --check               show the installed and the newest version
  -d, --down VERSION        change to an older version, 1.0.7 or newer
      --reconfigure         ask for port, password, read-only mode, log and BBR again
  -C, --change-user USER    run the service as this user: root or torrserver
  -r, --remove              remove the program with all settings and torrents
  -h, --help                show this text

Options:
      --gst                 the program with GStreamer, which converts films for browsers (amd64 and arm64);
                            also installs GStreamer. Updates stay with it
      --no-gst              back to the program without GStreamer
      --root                run the service as root
      --silent              ask nothing. A new installation gets port 8090, no password, no log, the user torrserver
                            and BBR; an existing one keeps its settings
' 'Устанавливает, обновляет, настраивает и удаляет Rastorr в Linux с systemd.

Команды (без команды скрипт спросит сам):
  -i, --install [ВЕРСИЯ]    установить последнюю версию или указанную, например 1.0.9
  -u, --update              обновить до последней версии
  -c, --check               показать установленную и последнюю версии
  -d, --down ВЕРСИЯ         вернуться к более старой версии, начиная с 1.0.7
      --reconfigure         заново спросить порт, пароль, режим только для чтения, журнал и BBR
  -C, --change-user ИМЯ     от какого пользователя работает служба: root или torrserver
  -r, --remove              удалить программу вместе со всеми настройками и торрентами
  -h, --help                показать этот текст

Параметры:
      --gst                 программа с GStreamer, которая преобразует фильмы для браузеров (amd64 и arm64);
                            GStreamer тоже будет установлен. Обновления сохраняют этот вариант
      --no-gst              вернуться к программе без GStreamer
      --root                служба работает от root
      --silent              ничего не спрашивать. Новая установка получит порт 8090, без пароля, без журнала,
                            пользователя torrserver и BBR; у существующей настройки сохранятся
'
}

# --- What is there ---

find_arch() {
    case $(uname -m) in
        x86_64 | amd64) arch=amd64 ;;
        i?86) arch=386 ;;
        aarch64 | arm64) arch=arm64 ;;
        armv7* | armv8l) arch=arm7 ;;
        armv5* | armv6*) arch=arm5 ;;
        riscv64) arch=riscv64 ;;
        *) fail 'There is no ready script for this processor (%s). See the files at %s' \
            'Для этого процессора (%s) скрипт не подходит. Файлы программы: %s' "$(uname -m)" "$REPO/releases" ;;
    esac
}

file_name() {
    if [[ $gst == y ]]; then echo "Rastorr-gst-linux-$arch"; else echo "Rastorr-linux-$arch"; fi
}

version_of() { "$1" --version 2> /dev/null | awk 'NR == 1 { print $2 }'; }

# Finds the installed program and what it is configured to do.
look() {
    local kind file words=() i line unit=$DIR/$SERVICE.service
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
    [[ $gst == n || $arch == amd64 || $arch == arm64 ]] ||
        fail 'The program with GStreamer exists only for amd64 and arm64' \
            'Программа с GStreamer есть только для amd64 и arm64'
    if [[ ! $program ]]; then
        for file in "$DIR"/TorrServer-*linux-*; do [[ ! -s $file ]] || original=$file; done
    fi

    # an update must not change the user: the files belong to the old one
    [[ $user || ! -f $unit ]] || user=$(sed -n 's/^User=//p' "$unit" | tail -n 1)
    user=${user:-$SERVICE_USER}

    port=8090 data=$DIR auth=n readonly=n log='' others=''
    line=$(sed -n 's/^DAEMON_OPTIONS=//p' "$DIR/$SERVICE.config" 2> /dev/null | tail -n 1) || true
    line=${line#\"} line=${line%\"}
    read -ra words <<< "$line"
    for ((i = 0; i < ${#words[@]}; i++)); do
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
            *) others+=" ${words[i]}" ;;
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

    if ! bbr_is_on; then
        ask n 'Switch on BBR for all of this system? It can make sending over the internet faster' \
            'Включить BBR для всей системы? Он может ускорить отдачу через интернет' && bbr=y
    fi
    return 0
}

# --- Doing it ---

# GStreamer 1.22 with its plugins, from the packages of the system.
install_gstreamer() {
    local missing=() check=() add=() packages=() name found
    if command -v dpkg > /dev/null && command -v apt-get > /dev/null; then
        packages=(gstreamer1.0-tools gstreamer1.0-libav gstreamer1.0-plugins-{base,good,bad,ugly})
        check=(dpkg -s) add=(apt-get -y install)
    elif command -v apt-get > /dev/null; then
        # ALT Linux
        packages=(gst-plugins-{base,good,bad,ugly}1.0 gst-libav)
        check=(rpm -q) add=(apt-get -y install)
    elif command -v dnf > /dev/null || command -v yum > /dev/null; then
        packages=(gstreamer1 gstreamer1-plugins-{base,good,bad-free,ugly-free} gstreamer1-plugin-libav)
        check=(rpm -q) add=("$(command -v dnf || command -v yum)" -y install)
    elif command -v pacman > /dev/null; then
        packages=(gstreamer gst-plugins-{base,good,bad,ugly} gst-libav)
        check=(pacman -Q) add=(pacman -S --noconfirm --needed)
    else
        tell 'Install GStreamer 1.22 or newer with its plugins yourself' \
            'Установите GStreamer 1.22 или новее с дополнениями самостоятельно'
        return
    fi
    for name in "${packages[@]}"; do "${check[@]}" "$name" &> /dev/null || missing+=("$name"); done
    if [[ ${#missing[@]} -gt 0 ]]; then
        tell 'Installing packages: %s' 'Устанавливаются пакеты: %s' "${missing[*]}"
        [[ ${add[0]} != apt-get ]] || apt-get -q update < /dev/null || true
        # one that this system does not have must not keep the others out
        for name in "${missing[@]}"; do
            "${add[@]}" "$name" < /dev/null ||
                tell '%s could not be installed, some films may not play' \
                    'Не удалось установить %s, часть фильмов может не воспроизводиться' "$name"
        done
    fi
    found=$(gst-launch-1.0 --version 2> /dev/null | sed -n 's/^GStreamer //p') || true
    if [[ $found && $(printf '%s\n' 1.22 "$found" | sort -V | head -n 1) != 1.22 ]]; then
        tell 'GStreamer %s is too old: films are converted only with 1.22 or newer' \
            'GStreamer %s слишком старый: преобразование работает только с 1.22 и новее' "$found"
    fi
}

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

make_user() {
    [[ $user != root ]] || return 0
    id "$user" &> /dev/null ||
        useradd --system --home-dir "$DIR" --no-create-home --shell /bin/false --comment Rastorr "$user" ||
        fail 'The user %s could not be created. With --root the service runs as root' \
            'Не удалось создать пользователя %s. С параметром --root служба работает от root' "$user"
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

write_files() {
    local options="--port $port --path $data"
    [[ $readonly == n ]] || options+=' --rdb'
    [[ ! $log ]] || options+=" --logpath $log"
    [[ $auth == n ]] || options+=' --httpauth'
    printf 'DAEMON_OPTIONS="%s"\n' "$options$others" > "$DIR/$SERVICE.config"
    cat > "$DIR/$SERVICE.service" << EOF
[Unit]
Description=Rastorr - torrents over HTTP
Wants=network-online.target
After=network.target

[Service]
User=$user
EnvironmentFile=$DIR/$SERVICE.config
ExecStart=$DIR/$(file_name) \$DAEMON_OPTIONS
TimeoutStopSec=30
Restart=on-failure
RestartSec=5s

[Install]
WantedBy=multi-user.target
EOF
    mkdir -p "$UNITS"
    ln -sf "$DIR/$SERVICE.service" "$UNITS/$SERVICE.service"
    chown -R "$user:" "$DIR"
}

bbr_is_on() { [[ $(sysctl -n net.ipv4.tcp_congestion_control 2> /dev/null) == bbr ]]; }

switch_bbr_on() {
    ! bbr_is_on || return 0
    modprobe tcp_bbr 2> /dev/null || true
    if ! sysctl -n net.ipv4.tcp_available_congestion_control 2> /dev/null | grep -qw bbr; then
        say 'This system has no BBR, it stays as it is' 'В этой системе нет BBR, всё остаётся как есть'
        return 0
    fi
    printf 'net.core.default_qdisc=fq\nnet.ipv4.tcp_congestion_control=bbr\n' > "$BBR_SETTINGS"
    echo tcp_bbr > "$BBR_MODULE"
    sysctl -q -p "$BBR_SETTINGS" &> /dev/null || true
    if bbr_is_on; then say 'BBR is on' 'BBR включён'; else say 'BBR works after a restart' 'BBR заработает после перезагрузки'; fi
}

stop() { systemctl stop "$SERVICE" 2> /dev/null || true; }

start() {
    local i
    if (: < "/dev/tcp/127.0.0.1/$port") 2> /dev/null; then
        fail 'Another program uses port %s. Stop it, or choose another port with --reconfigure' \
            'Порт %s занят другой программой. Остановите её или выберите другой порт командой --reconfigure' "$port"
    fi
    systemctl daemon-reload
    systemctl -q enable "$SERVICE"
    systemctl restart "$SERVICE"
    for ((i = 0; i < 40; i++)); do
        # any answer will do, also one that asks for a password
        ! curl -s -o /dev/null --noproxy '*' --max-time 2 "http://127.0.0.1:$port/echo" || return 0
        systemctl -q is-active "$SERVICE" || break
        sleep 0.5
    done
    # with --https-only nobody answers at this port
    ! systemctl -q is-active "$SERVICE" || return 0
    journalctl -u "$SERVICE" -n 15 --no-pager -o cat >&2 || true
    [[ ! $log ]] || tail -n 15 "$log" >&2 || true
    fail 'Rastorr did not start, the lines above may say why. After that: systemctl status %s' \
        'Rastorr не запустился, причина может быть в строках выше. Подробнее: systemctl status %s' "$SERVICE"
}

address() {
    local found=''
    found=$(ip -4 route get 1.1.1.1 2> /dev/null | sed -n 's/.* src \([0-9.]*\).*/\1/p' | head -n 1) || true
    echo "${found:-localhost}"
}

# Brings the installation to this version and to the settings that look, configure or the options have left.
set_up() {
    local tag=$1 name file
    name=$(file_name)
    [[ -d /run/systemd/system ]] ||
        fail 'This system does not use systemd, so there are no services. How to start the program without: %s' \
            'В этой системе нет systemd, поэтому службу не создать. Как запускать программу без неё: %s' "$REPO#start"
    [[ $gst == n ]] || install_gstreamer
    make_user
    mkdir -p "$DIR"
    if [[ $program != "$DIR/$name" || $version != "$tag" ]]; then
        download "$tag"
        stop
        mv -f "$DIR/$name.new" "$DIR/$name"
        for file in "$DIR"/Rastorr-*linux-*; do [[ $file == "$DIR/$name" ]] || rm -f "$file"; done
    fi
    stop
    keep_original
    write_files
    [[ $bbr != y ]] || switch_bbr_on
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
    if [[ $silent ]]; then
        [[ ! $first ]] || bbr=y
    else
        if [[ $first && $user != root ]]; then
            ask n 'Run the service as root? Usually that is not needed' \
                'Запускать службу от root? Обычно это не нужно' && user=root
        fi
        if [[ $arch == amd64 || $arch == arm64 ]]; then
            if ask $gst 'Install the program with GStreamer? It converts films that browsers cannot play' \
                'Установить программу с GStreamer? Она преобразует фильмы, которые браузер не умеет показывать'; then
                gst=y
            else
                gst=n
            fi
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

change_user() {
    [[ $new_user == root || $new_user == "$SERVICE_USER" ]] ||
        fail 'The user can be root or %s' 'Пользователь может быть root или %s' "$SERVICE_USER"
    look
    need_installed
    user=$new_user
    set_up "$version"
    tell 'The service runs as %s' 'Служба работает от пользователя %s' "$user"
}

remove() {
    [[ -d $DIR ]] || fail 'There is nothing in %s' 'В %s ничего нет' "$DIR"
    tell 'This deletes %s with the program, all settings and torrents' \
        'Будет удалена папка %s с программой, всеми настройками и торрентами' "$DIR"
    if [[ ! $silent ]] && ! ask n 'Delete it?' 'Удалить?'; then return; fi
    systemctl -q disable --now "$SERVICE" 2> /dev/null || true
    rm -f "$UNITS/$SERVICE.service" "$BBR_SETTINGS" "$BBR_MODULE"
    rm -rf "$DIR"
    systemctl daemon-reload 2> /dev/null || true
    # only the user that such a script has made
    if [[ $(getent passwd "$SERVICE_USER" | cut -d: -f6) == "$DIR" ]]; then userdel "$SERVICE_USER" || true; fi
    tell 'Rastorr is removed' 'Rastorr удалён'
}

interactive() {
    local answer
    echo
    answer=$(enter "$([[ $lang == ru ]] && echo 2 || echo 1)" '1 - English, 2 - Русский' '1 - English, 2 - Русский')
    if [[ $answer == 2 ]]; then lang=ru; else lang=en; fi
    tell 'Rastorr for Linux: installation and settings' 'Rastorr для Linux: установка и настройка'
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
            -C | --change-user | change-user)
                command=change_user new_user=${2:-}
                [[ $# -lt 2 ]] || shift ;;
            -r | --remove | remove) command=remove ;;
            -h | --help | help) usage; return ;;
            --gst) gst=y ;;
            --no-gst) gst=n ;;
            --root) user=root ;;
            --silent) silent=1 ;;
            *) usage >&2; fail 'Unknown: %s' 'Неизвестно: %s' "$1" ;;
        esac
        shift
    done
    [[ $EUID -eq 0 ]] || fail 'Start the script with sudo' 'Запустите скрипт через sudo'
    command -v curl > /dev/null || fail 'Install curl first' 'Сначала установите curl'
    if ! (: < /dev/tty) 2> /dev/null; then
        [[ $command ]] || fail 'Nobody can be asked here. Add a command, for example --install --silent' \
            'Здесь некого спросить. Добавьте команду, например --install --silent'
        silent=1
    fi
    "${command:-interactive}"
}

# in one line at the end: a script that was cut short does nothing, and no other program reads the rest of it
main "$@"; exit
