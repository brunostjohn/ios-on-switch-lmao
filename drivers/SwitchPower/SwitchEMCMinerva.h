// SPDX-License-Identifier: BSD-2-Clause-Patent
// The Switch v1 (T210, no BPMP firmware): hekate's L4T launch leaves the EMC at 800 MHz and every rate it keeps
// trained. Boot-arg switch-emc-khz=<kHz> moves it to the table's row at or below that rate with hekate's own Minerva cell
// (drivers/TegraMinerva) before the fixed-rate setup reads the clock, so display memory admission and the GPU's
// latency allowances plan at the new rate; a row at 1066 MHz or more then gets the cell's periodic training every
// 100 ms (and its over-temperature refresh every second) on this work loop, as hekate's GUI runs them. Off unless asked
// while it is new.
#if SWITCH_BOARD_ICOSA

unsigned SwitchEMC::raiseIcosaEmc(unsigned now)
{
    unsigned want = 0;
    if (!PE_parse_boot_argn("switch-emc-khz", &want, sizeof(want)) || !want)
        return now;
    char why[192] = "", rows[96] = "";
    const int err = tegra_minerva_switch(now, want, why, sizeof(why), rows, sizeof(rows));
    const unsigned after = carEmcKhz();
    // Also in the power journal (Switch/power.log on the card), which needs no Mac to read.
    if (err) {
        IOLog("SwitchEMC: Minerva: EMC stays at %u kHz: %s (%d); hekate's table: %s MHz\n", after, why, err,
              rows[0] ? rows : "none");
        switch_power_journal("SwitchEMC: Minerva: EMC stays at %u kHz: %s (%d)", after, why, err);
    } else {
        IOLog("SwitchEMC: Minerva: EMC %u -> %u kHz (cell row %u kHz, %s); hekate's table: %s MHz\n", now, after,
              tegra_minerva_rate(), switchclk::emcSourceName(switchclk::readEmc(car).source), rows);
        switch_power_journal("SwitchEMC: Minerva: EMC %u -> %u kHz (%s); table %s MHz", now, after,
                             switchclk::emcSourceName(switchclk::readEmc(car).source), rows);
    }
    return after;
}

void SwitchEMC::minervaFired(OSObject *owner, IOTimerEventSource *timer)
{
    auto *self = static_cast<SwitchEMC *>(owner);
    const unsigned held = tegra_minerva_rate();
    const unsigned now = self->carEmcKhz();
    // A clock the cell did not set (SC7's warm boot restores the boot chain's) has no row the cell trains: stop.
    if (!held || now + held / 100u < held || now > held + held / 100u) {
        IOLog("SwitchEMC: Minerva: periodic training stopped: the EMC runs %u kHz, the cell holds %u kHz\n", now, held);
        switch_power_journal("SwitchEMC: Minerva: periodic training stopped: EMC %u kHz, cell %u kHz", now, held);
        return;
    }
    tegra_minerva_tick();
    timer->setTimeoutMS(kMinervaTrainMS);
}

void SwitchEMC::startMinervaTraining()
{
    if (tegra_minerva_rate() < kMinervaTrainFromKhz)
        return;
    minervaTimer = IOTimerEventSource::timerEventSource(this, &SwitchEMC::minervaFired);
    if (!minervaTimer || loop->addEventSource(minervaTimer) != kIOReturnSuccess) {
        IOLog("SwitchEMC: Minerva: no timer for periodic training: EMC at %u kHz without it\n", carEmcKhz());
        return;
    }
    minervaTimer->setTimeoutMS(kMinervaTrainMS);
}

#endif
