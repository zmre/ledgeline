<!-- Settings → General's "Apple Health", in the iPhone and iPad app only. The
     app's own sheet does the rest: only it can read Health. -->
<script lang="ts">
    import {openHealth} from "#lib/native/app.js";
</script>

<section class="mt-6 flex flex-col items-start gap-1" aria-label="Apple Health" data-testid="health-settings">
    <h3 class="font-semibold">Apple Health</h3>
    <p class="text-xs text-base-content/60">
        Write steps, sleep, workouts and more into these books each day, for trackers and dashboards. Off until you set it up.
    </p>
    <button type="button" class="btn mt-1 btn-sm" data-control onclick={() => openHealth()} data-testid="health-open">Apple Health…</button>
</section>
