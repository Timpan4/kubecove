export type StatusTone = "neutral" | "success" | "warning" | "error" | "info";

const statusLabelClasses = "h-5 rounded-[var(--kc-radius)] border-transparent px-[var(--kc-inset)] py-0 text-[length:var(--kc-label)] leading-[var(--kc-line)] shadow-none";

export const STATUS_BADGE_STYLES = {
	neutral: {
		variant: "secondary",
		className: statusLabelClasses,
	},
	success: {
		variant: "outline",
		className:
			`${statusLabelClasses} bg-[var(--kc-success)]/10 text-[color:var(--kc-success)]`,
	},
	warning: {
		variant: "outline",
		className:
			`${statusLabelClasses} bg-[var(--kc-warning)]/10 text-[color:var(--kc-warning)]`,
	},
	error: {
		variant: "destructive",
		className: `${statusLabelClasses} bg-[var(--kc-danger)]/10 text-[color:var(--kc-danger)]`,
	},
	info: {
		variant: "outline",
		className:
			`${statusLabelClasses} bg-sky-500/10 text-sky-300`,
	},
} satisfies Record<
	StatusTone,
	{
		variant: "secondary" | "destructive" | "outline";
		className: string;
	}
>;
