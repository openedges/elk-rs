/*******************************************************************************
 * Copyright (c) 2019 TypeFox and others.
 *
 * This program and the accompanying materials are made available under the
 * terms of the Eclipse Public License 2.0 which is available at
 * https://www.eclipse.org/legal/epl-2.0.
 *
 * This Source Code may also be made available under the following Secondary
 * Licenses when the conditions for such availability set forth in the Eclipse
 * Public License v. 2.0 are satisfied: GPL-3.0 which is available at
 * https://www.gnu.org/licenses/gpl-3.0-standalone.html.
 *
 * SPDX-License-Identifier: EPL-2.0 OR GPL-3.0-or-later
 *******************************************************************************/

declare class ELK {
    static readonly default: typeof ELK;
    constructor(args?: ELK.ELKConstructorArguments);
    layout<T extends ELK.ElkNode>(
        graph: T,
        args?: ELK.ElkLayoutArguments
    ): Promise<Omit<T, 'children'> & { children?: (NonNullable<T['children']>[number] & ELK.ElkNode)[] }>;
    knownLayoutAlgorithms(): Promise<ELK.ElkLayoutAlgorithmDescription[]>;
    knownLayoutOptions(): Promise<ELK.ElkLayoutOptionDescription[]>;
    knownLayoutCategories(): Promise<ELK.ElkLayoutCategoryDescription[]>;
    terminateWorker(): void;
}

declare namespace ELK {
    export interface LayoutOptions {
        [key: string]: string
    }

    export interface ElkPoint {
        x: number
        y: number
    }

    export interface ElkGraphElement {
        id?: string
        labels?: ElkLabel[]
        layoutOptions?: LayoutOptions
    }

    export interface ElkShape extends ElkGraphElement {
        x?: number
        y?: number
        width?: number
        height?: number
    }

    export interface ElkNode extends ElkShape {
        id: string
        children?: ElkNode[]
        ports?: ElkPort[]
        edges?: ElkExtendedEdge[]
    }

    export interface ElkPort extends ElkShape {
        id: string
    }

    export interface ElkLabel extends ElkShape {
        text?: string
    }

    /**
     * @deprecated use ElkExtendedEdge directly
     */
    export interface ElkEdge extends ElkGraphElement {
        id: string
        container?: string
        junctionPoints?: ElkPoint[]
    }

    /**
     * @deprecated use ElkExtendedEdge instead
     */
    export interface ElkPrimitiveEdge extends ElkEdge {
        source: string
        sourcePort?: string
        target: string
        targetPort?: string
        sourcePoint?: ElkPoint
        targetPoint?: ElkPoint
        bendPoints?: ElkPoint[]
    }

    export interface ElkExtendedEdge extends ElkEdge {
        sources: string[]
        targets: string[]
        sections?: ElkEdgeSection[]
    }

    export interface ElkEdgeSection extends ElkGraphElement {
        id: string
        startPoint: ElkPoint
        endPoint: ElkPoint
        bendPoints?: ElkPoint[]
        incomingShape?: string
        outgoingShape?: string
        incomingSections?: string[]
        outgoingSections?: string[]
    }

    export interface ElkLayoutArguments {
        layoutOptions?: LayoutOptions
        logging?: boolean
        measureExecutionTime?: boolean
    }

    export interface ElkCommonDescription {
        id?: string
        name?: string
        description?: string
    }

    export interface ElkLayoutAlgorithmDescription extends ElkCommonDescription {
        category?: string
        knownOptions?: string[]
        supportedFeatures?: string[]
    }

    export interface ElkLayoutOptionDescription extends ElkCommonDescription {
        group?: string
        type?: string
        targets?: string[]
    }

    export interface ElkLayoutCategoryDescription extends ElkCommonDescription {
        knownLayouters?: string[]
    }

    export interface ElkWorker {
        postMessage(message: any): void;
        terminate(): void;
        onmessage?: any;
    }

    export interface ElkBackend {
        layout_json(graphJson: string, optionsJson: string): string | Promise<string>;
        layout_json_bytes?(graphUtf8: Uint8Array, optionsUtf8: Uint8Array): string;
        known_layout_algorithms(): string | Promise<string>;
        known_layout_options(): string | Promise<string>;
        known_layout_categories(): string | Promise<string>;
    }

    export interface ELK {
        layout<T extends ElkNode>(
            graph: T,
            args?: ElkLayoutArguments
        ): Promise<Omit<T, 'children'> & { children?: (NonNullable<T['children']>[number] & ElkNode)[] }>;
        knownLayoutAlgorithms(): Promise<ElkLayoutAlgorithmDescription[]>;
        knownLayoutOptions(): Promise<ElkLayoutOptionDescription[]>;
        knownLayoutCategories(): Promise<ElkLayoutCategoryDescription[]>;
        terminateWorker(): void;
    }

    export interface ELKConstructorArguments {
        defaultLayoutOptions?: LayoutOptions
        algorithms?: string[]
        workerUrl?: string
        workerFactory?: (url?: string) => ElkWorker
        backend?: ElkBackend
    }
}

export = ELK;
