import Gio from 'gi://Gio';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import {getInputSourceManager} from 'resource:///org/gnome/shell/ui/status/keyboard.js';

const BUS_NAME = 'local.ubuntu26setup.InputSourceSwitch';
const OBJECT_PATH = '/local/ubuntu26setup/InputSourceSwitch';

const DBUS_INTERFACE = `
<node>
  <interface name="${BUS_NAME}">
    <method name="Toggle">
      <arg type="b" direction="out" name="success"/>
      <arg type="s" direction="out" name="message"/>
    </method>
    <method name="ActivateIndex">
      <arg type="u" direction="in" name="index"/>
      <arg type="b" direction="out" name="success"/>
      <arg type="s" direction="out" name="message"/>
    </method>
    <method name="ActivateId">
      <arg type="s" direction="in" name="id"/>
      <arg type="b" direction="out" name="success"/>
      <arg type="s" direction="out" name="message"/>
    </method>
    <method name="Get">
      <arg type="s" direction="out" name="id"/>
      <arg type="u" direction="out" name="index"/>
      <arg type="s" direction="out" name="shortName"/>
      <arg type="s" direction="out" name="displayName"/>
    </method>
    <method name="List">
      <arg type="a(usss)" direction="out" name="sources"/>
    </method>
  </interface>
</node>
`;

class InputSourceSwitchDBus {
    _getSources() {
        const inputSources = getInputSourceManager().inputSources;
        return Object.keys(inputSources)
            .sort((a, b) => Number(a) - Number(b))
            .map(index => inputSources[index]);
    }

    _describe(source) {
        return `${source.index}:${source.id}:${source.shortName}:${source.displayName}`;
    }

    _activate(source) {
        if (!source)
            return [false, 'Input source not found'];

        source.activate(false);
        return [true, `Activated ${this._describe(source)}`];
    }

    Toggle() {
        const sources = this._getSources();
        if (sources.length < 2)
            return [false, `Need at least two input sources, found ${sources.length}`];

        const current = getInputSourceManager().currentSource;
        const currentPos = sources.findIndex(source =>
            current && source.index === current.index);
        const nextPos = currentPos >= 0 ? (currentPos + 1) % sources.length : 0;

        return this._activate(sources[nextPos]);
    }

    ActivateIndex(index) {
        return this._activate(this._getSources().find(source => source.index === index));
    }

    ActivateId(id) {
        return this._activate(this._getSources().find(source => source.id === id));
    }

    Get() {
        const current = getInputSourceManager().currentSource;
        if (!current)
            return ['', 0, '', ''];

        return [current.id, current.index, current.shortName, current.displayName];
    }

    List() {
        return this._getSources().map(source => [
            source.index,
            source.id,
            source.shortName,
            source.displayName,
        ]);
    }
}

export default class InputSourceSwitchExtension extends Extension {
    enable() {
        this._service = new InputSourceSwitchDBus();

        this._dbusObject = Gio.DBusExportedObject.wrapJSObject(DBUS_INTERFACE, this._service);
        this._dbusObject.export(Gio.DBus.session, OBJECT_PATH);
        this._nameId = Gio.DBus.session.own_name(
            BUS_NAME,
            Gio.BusNameOwnerFlags.NONE,
            null,
            name => console.error(`${this.uuid}: lost D-Bus name ${name}`));
    }

    disable() {

        if (this._nameId) {
            Gio.DBus.session.unown_name(this._nameId);
            this._nameId = 0;
        }

        if (this._dbusObject) {
            this._dbusObject.unexport();
            this._dbusObject.run_dispose();
            this._dbusObject = null;
        }

        this._service = null;
    }
}
