import { BookOpen, CircleHelp, MessageSquare } from 'lucide-react';

const REPOSITORY = 'https://github.com/Open-Oxide-Org/openoxide';

export const HELP_LINKS = [
    { label: 'Documentation', href: `${REPOSITORY}#readme`, icon: BookOpen },
    { label: 'Support', href: `${REPOSITORY}/issues`, icon: CircleHelp },
    { label: 'Feedback', href: `${REPOSITORY}/issues/new`, icon: MessageSquare },
];

export const SPONSOR_URL = 'https://buymeacoffee.com/openoxide';
