import type { StreamChannel } from "./stream-channel";
import type { ArgoApplicationRef, ArgoOperationRequest, ArgoServerEndpoint } from "./gitops-types";
import type { AggregatedLogStreamRequest, ArgoManagedResource, DiscoveredResourceKind, FluxResourceKind, PodLogStreamRequest, ResourceListRequest, StreamMessage, TopologyMode, YamlApplyRequest } from "./types";

export type MockLogOptions = Partial<Pick<PodLogStreamRequest, "batchLines" | "previous" | "timeRange" | "container" | "tailLines" | "sinceSeconds">>;
type MockRequest = Partial<ArgoOperationRequest & YamlApplyRequest & Pick<AggregatedLogStreamRequest, "targetKind" | "targetName" | "selection">> & MockLogOptions;
export interface MockArgs {
    cancelScope?: string;
    requestId?: string;
    content?: string;
    command?: string;
    args?: MockArgs;
	yamlEncoding?: YamlApplyRequest["yamlEncoding"];
	yamlViewMode?: "kubectl" | "applyClean";
	application?: Partial<ArgoApplicationRef>;
	channel?: Pick<StreamChannel<StreamMessage>, "onmessage">;
	clusterContext?: string;
	endpoint?: ArgoServerEndpoint;
	envVar?: string;
	id?: string;
	streamId?: string;
	selection?: AggregatedLogStreamRequest["selection"];
	kind?: string;
	kubeconfigEnvVar?: string;
	mode?: TopologyMode;
	name?: string;
	namespace?: string | null;
	namespaces?: string[];
	profileId?: string;
	rememberCredential?: boolean;
	request?: MockRequest;
	requests?: ResourceListRequest[];
	resource?: ArgoManagedResource;
	resourceKind?: DiscoveredResourceKind | FluxResourceKind;
    keys?: import("./types").ResourceWatchStart[];
	serverUrl?: string;
	target?: import("./delivery-types").DeliveryTraceTarget | import("./flux-automation-types").FluxAutomationTarget | import("./profile-types").ProfileTarget;
	token?: string;
	uid?: string;
	update?: import("./account-types").KubecoveUserUpdate | import("./my-workspace-types").MyWorkspaceUpdate;
	show?: boolean;
	scope?: import("./source-consumers-types").SourceConsumersScope;
	storageName?: string;
    path?: string;
    paths?: string[];
	transport?: "connected" | "kubernetes";
	username?: string;
	workspaceId?: string;
}

export type MockResult = boolean | number | object | string | null | undefined;
export type MockHandler = (args: MockArgs) => MockResult | Promise<MockResult>;
export function readMockArgs<Args extends object>(args: Args | undefined): MockArgs {
	if (args === undefined) return {};
	// SAFETY: browser mocks are called only through typed Tauri wrappers whose command arguments
	// match the corresponding handler fields declared by MockArgs.
	return args as MockArgs;
}
