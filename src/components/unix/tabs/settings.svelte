<script lang="ts">
    import { onMount } from 'svelte';
    import { addAlert } from '../../../stores/alert';
    import { configStore } from '../../../stores/config';
    import {
        getConfigCopy,
        writeConfig,
        type ConfigUnixFetchFormat,
    } from '../../../util/config';
    import { getAvailableTimeZones, getUserTimeZone } from '../../../util/date';
    import Shortcut from '../../settings/shortcut.svelte';

    // Variables.
    let timeZones: string[] = $state([]);
    let timeZone: string = $state(getUserTimeZone());
    let fetchFormat: ConfigUnixFetchFormat = $state('auto');

    async function saveTimeZone() {
        // If the time zone is not valid.
        if (!timeZones.includes(timeZone) || !$configStore) return;

        // Update config.
        let newConfig = getConfigCopy($configStore);
        newConfig.unix.timeZone = timeZone;
        configStore.set(newConfig);
        await writeConfig(newConfig);

        addAlert({
            type: 'success',
            message: 'Saved time zone!',
            timeout: 5000,
        });
    }

    async function saveFetchFormat() {
        if (!$configStore) return;

        // Update config.
        let newConfig = getConfigCopy($configStore);
        newConfig.unix.fetchFormat = fetchFormat;
        configStore.set(newConfig);
        await writeConfig(newConfig);

        addAlert({
            type: 'success',
            message: 'Saved fetch format!',
            timeout: 5000,
        });
    }

    onMount(() => {
        // Get list of time zones and current time zone.
        timeZones = getAvailableTimeZones().concat(['UTC / GMT']);
        timeZone = $configStore?.unix?.timeZone ?? getUserTimeZone();

        // Set fetch format.
        fetchFormat = $configStore?.unix?.fetchFormat ?? 'auto';
    });
</script>

<div class="p-4 bg-accent">
    <div class="mb-8">
        <p class="text-lg">Unix To Readable Popup</p>
        <p class="text-xs mb-8">
            Below are the settings for the popup for converting unix numbers to
            a human readable date format.
        </p>

        <div class="mb-8">
            <p>Shortcut</p>
            <Shortcut name="unixToReadable" />
        </div>

        <div class="mb-8">
            <p>Conversion Time Zone</p>
            <div class="flex space-x-2 items-center">
                <div>
                    <input
                        class="input"
                        type="text"
                        list="timeZones"
                        bind:value={timeZone}
                        onchange={saveTimeZone}
                    />
                    {#if timeZones}
                        <datalist id="timeZones">
                            {#each timeZones as t}
                                <option value={t}>{t}</option>
                            {/each}
                        </datalist>
                    {/if}
                </div>
            </div>
        </div>

        <div>
            <p>Fetch Format</p>
            <p class="text-xs">
                This is the format that the unix timestamp will be parsed from
                (auto will determine based on length of the timestamp and is
                recommended).
            </p>
            <div class="flex space-x-2 items-center">
                <div>
                    <select
                        class="input"
                        bind:value={fetchFormat}
                        onchange={saveFetchFormat}
                    >
                        <option value="auto">Auto</option>
                        <option value="seconds">Seconds</option>
                        <option value="milliseconds">Milliseconds</option>
                        <option value="microseconds">Microseconds</option>
                        <option value="nanoseconds">Nanoseconds</option>
                    </select>
                </div>
            </div>
        </div>
    </div>
</div>
