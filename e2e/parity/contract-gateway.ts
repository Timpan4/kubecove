import { type StepParsers, noPayload, string, strings } from "./contract-values";

export const gatewaySteps = {
	/** One evidence card, named by its object, showing each text as a whole value or condition. */
	expectGatewayCard: (item) => ({ card: string(item.card), texts: strings(item.texts, false) }),
	/** A line in the evidence panel outside a card: a note, a failure or a caveat. */
	expectGatewayText: (item) => ({ text: string(item.text) }),
	expectNoGatewayText: (item) => ({ text: string(item.text) }),
	openGatewayTarget: (item) => ({ card: string(item.card), target: string(item.target) }),
	/** Why an object did not open, inside the card of the clicked button and in the viewport. */
	expectGatewayOpenError: (item) => ({ card: string(item.card), text: string(item.text) }),
	refreshGateway: noPayload,
	/** The outcome of one Ingress route, grouped with that route. */
	expectRouteOutcome: (item) => ({ route: string(item.route), text: string(item.text) }),
} satisfies StepParsers;
