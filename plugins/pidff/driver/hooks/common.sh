# Shared by the hooks of the standard force feedback driver (sourced, not run).

ROOT="${SIMRIG_TEST_ROOT:-}"
PACKAGE=hid-universal-pidff
MODULE=hid_universal_pidff
VERSION=$(cat "$SIMRIG_DRIVER_DIR/universal-pidff.version")
SOURCE="$SIMRIG_DRIVER_DIR/universal-pidff"
DATA="${SIMRIG_DRIVER_DATA:?}"
RULES=71-simrig-pidff.rules
# The bases hid-universal-pidff drives (hid-ids.h), as "vendor:product" pairs.
BASES="3416:0301 3416:0302 2433:f300 2433:f301 2433:f303 2433:f306 0483:a355 045b:59d7 10f5:7077"
# Every device the udev rules cover, as "vendor:product" pairs.
COVERED="$BASES 1209:ffb0 0483:a3be"
# Every device of the plugin. udev gives the VRS rim to the user and games by itself, and the
# kernel's generic driver drives it.
DEVICES="$COVERED 0483:a44c"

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

# has_node USB_DEVICE TEST: one of the input nodes of a USB device passes the test.
has_node() {
    for node in "$1"/*/*/input/input*/event*; do
        "$2" "$node" && return 0
    done
    return 1
}

# check_devices TEST: `true` when every device plugged in has a node that passes the test, `false`
# when one has none, `null` when no device is plugged in.
check_devices() {
    passed=null
    for file in "$ROOT"/sys/bus/usb/devices/*/idVendor; do
        dev=${file%/idVendor}
        # A device can be unplugged meanwhile.
        { read -r vendor < "$file" && read -r product < "$dev/idProduct"; } 2>/dev/null || continue
        case " $DEVICES " in *" $vendor:$product "*) ;; *) continue ;; esac
        if ! has_node "$dev" "$1"; then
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

# The bases start again, as if replugged: the module just built takes them.
replug_bases() {
    for base in $BASES; do
        usb_replug "${base%:*}" "${base#*:}"
    done
}
