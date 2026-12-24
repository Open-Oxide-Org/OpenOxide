import { Head, router } from '@inertiajs/react';
import { Ban, History, Pause, Play } from 'lucide-react';
import { useEffect } from 'react';
import { SectionHeader } from '../components/ListKit';
import { cancelSchedule, isScheduleActive, ScheduleRuns } from '../components/shared/ScheduleHistorySheet';
import type { ScriptSchedule } from '../components/shared/ScriptSchedules';
import { Button } from '../components/ui/button';
import { describeCron } from '../lib/cron';
import { setPageContext } from '../lib/pageContextNav';

export default function ScheduleShow({ schedule, target }: { schedule: ScriptSchedule; target: string }) {
    const active = isScheduleActive(schedule.last_status);
    const when = describeCron(schedule.cron_expression, schedule.timezone ?? 'UTC') ?? schedule.cron_expression;

    useEffect(() => {
        setPageContext({
            label: 'Schedules',
            backHref: '/schedules',
            items: [{ id: 'runs', label: 'Runs', icon: History }],
            active: 'runs',
            onSelect: () => {},
        });
        return () => setPageContext(null);
    }, []);

    return (
        <>
            <Head title={`${schedule.name} · Schedules`} />
            <SectionHeader
                title={schedule.name}
                description={
                    <span title={schedule.cron_expression}>
                        {when} · {target}
                    </span>
                }
                action={
                    <>
                        <Button
                            variant="outline"
                            size="sm"
                            onClick={() =>
                                router.patch(
                                    `/schedules/${schedule.id}/enabled`,
                                    { enabled: !schedule.enabled },
                                    { preserveScroll: true },
                                )
                            }
                        >
                            <Pause /> {schedule.enabled ? 'Pause' : 'Enable'}
                        </Button>
                        {active ? (
                            <Button variant="outline" size="sm" onClick={() => cancelSchedule(schedule.id)}>
                                <Ban /> Cancel run
                            </Button>
                        ) : (
                            <Button
                                size="sm"
                                onClick={() =>
                                    router.post(`/schedules/${schedule.id}/run`, {}, { preserveScroll: true })
                                }
                            >
                                <Play /> Run now
                            </Button>
                        )}
                    </>
                }
            />
            <ScheduleRuns schedule={schedule} reloadProp="schedule" />
        </>
    );
}
