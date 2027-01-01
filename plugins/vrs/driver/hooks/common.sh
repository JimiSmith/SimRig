# Shared by the hooks of the VRS driver (sourced, not run).

ROOT="${SIMRIG_TEST_ROOT:-}"
PACKAGE=hid-universal-pidff
MODULE=hid_universal_pidff
VERSION=$(cat "$SIMRIG_DRIVER_DIR/universal-pidff.version")
SOURCE="$SIMRIG_DRIVER_DIR/universal-pidff"
DATA="${SIMRIG_DRIVER_DATA:?}"
RULES=71-simrig-vrs.rules
# The devices, as "vendor:product" pairs. hid-universal-pidff drives the base.
BASE=0483:a355
RIM=0483:a44c
# What the udev rules list as joysticks: the base and the pedals.
COVERED="$BASE 0483:a3be"
# Every device of the plugin. udev gives the inputs of the R295 to the user and games by itself, and
# the kernel's generic driver drives it.
DEVICES="$COVERED $RIM"

for recipe in prereq status dkms secureboot udev module; do
    . "$SIMRIG_DRIVER_DIR/recipes/$recipe.sh"
done

rules_installed() {
    [ -f "$DATA/rules" ]
}

# node_opens NODE: the user can read an input node (its sysfs directory) and send it forces.
node_opens() {
    [ -r "$ROOT/dev/input/${1##*/}" ] && [ -w "$ROOT/dev/input/${1##*/}" ]
}

# node_ready NODE: the user can open an input node and udev lists it as a joystick, as games need.
node_ready() {
    node_opens "$1" && read -r number < "$1/dev" &&
        grep -qsx 'E:ID_INPUT_JOYSTICK=1' "$ROOT/run/udev/data/c$number"
}

# settings_open USB_DEVICE: the user can read and write its hidraw nodes, where its settings are.
settings_open() {
    for node in "$1"/*/*/hidraw/hidraw*; do
        [ -e "$node" ] || continue
        [ -r "$ROOT/dev/${node##*/}" ] && [ -w "$ROOT/dev/${node##*/}" ] || return 1
    done
}

# has_node USB_DEVICE TEST: one of the input nodes of a USB device passes the test.
has_node() {
    for node in "$1"/*/*/input/input*/event*; do
        "$2" "$node" && return 0
    done
    return 1
}

# check_devices TEST: `true` when every device plugged in has a node that passes the test, and the
# settings of a base and a rim open; `false` when one does not; `null` when no device is plugged in.
check_devices() {
    passed=null
    for file in "$ROOT"/sys/bus/usb/devices/*/idVendor; do
        dev=${file%/idVendor}
        # A device can be unplugged meanwhile.
        { read -r vendor < "$file" && read -r product < "$dev/idProduct"; } 2>/dev/null || continue
        case " $DEVICES " in *" $vendor:$product "*) ;; *) continue ;; esac
        opens=true
        has_node "$dev" "$1" || opens=false
        case $vendor:$product in "$BASE" | "$RIM") settings_open "$dev" || opens=false ;; esac
        if ! $opens; then
            echo false
            return 0
        fi
        passed=true
    done
    echo "$passed"
}

# true when the devices plugged in work already and none needs SimRig's rules or module.
only_self_sufficient() {
    [ "$(check_devices node_ready)" = true ] &&
        [ "$(DEVICES=$COVERED check_devices node_ready)" = null ]
}

# The base starts again, as if replugged: the module just built takes it.
replug_base() {
    usb_replug "${BASE%:*}" "${BASE#*:}"
}
